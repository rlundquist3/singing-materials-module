use core::fmt::Write;
use core::{
    cell::RefCell,
    sync::atomic::{AtomicBool, Ordering},
};
use daisy_embassy::hal::{
    adc::{Adc, AnyAdcChannel, SampleTime},
    exti::ExtiInput,
    mode::Async,
    peripherals::ADC1,
};
use dsp_core::engines::singing_materials::voice::SingingMaterialsVoice;
use dsp_core::oscillator::Waveform;
use dsp_core::utils::LFO_FREQ_RANGE;
use dsp_core::voices::Voice;
use embassy_futures::select::select_array;
use embassy_stm32::peripherals::ADC2;
use embassy_sync::watch::Watch;
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel};
use embassy_time::{Duration, Instant, Timer};
use heapless::String;
use logger::serial_log;

use crate::{SharedVoice, display::DISPLAY_REFRESH};

pub static CONTROL_BUFFER: Channel<CriticalSectionRawMutex, ControlEvent, 16> = Channel::new();
pub static NAVIGATION_LOCATION: Watch<CriticalSectionRawMutex, usize, 2> = Watch::new();
pub static IS_EDITING: AtomicBool = AtomicBool::new(false);
pub static CV_PARAM: Watch<CriticalSectionRawMutex, Param, 3> = Watch::new();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Param {
    Material,
    Species,
    Shape,
    NoCV,
    Temp,
    Mix,
    Bandwidth,
    LfoFreq,
}
impl Param {
    fn next_cv_param(&self, change: i8) -> Param {
        let cv_params = [
            Param::NoCV,
            Param::Temp,
            Param::Mix,
            Param::Bandwidth,
            Param::LfoFreq,
        ];
        let current_index = cv_params.iter().position(|p| p == self).unwrap_or(0);

        cv_params[(current_index as i8 + change).rem_euclid(cv_params.len() as i8) as usize]
    }
}
impl core::fmt::Display for Param {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let s = match self {
            Param::Material => "material",
            Param::Species => "species",
            Param::Shape => "shape",
            Param::NoCV => "none",
            Param::Temp => "temp",
            Param::Mix => "mix",
            Param::Bandwidth => "bandwidth",
            Param::LfoFreq => "lfo freq",
        };

        f.write_str(s)
    }
}

#[derive(Clone, Copy, Debug)]
pub enum ControlEvent {
    Material(i8),
    Species(i8),
    Shape(Waveform),
    Temp(f32),
    Mix(f32),
    Bandwidth(f32),
    LfoFreq(f32),
}

const ENCODER_DEBOUNCE: Duration = Duration::from_millis(10);
const NAVIGATION_LOCATION_COUNT: i8 = 3;
#[embassy_executor::task]
pub async fn encoder_rotate_handler(
    mut clk: ExtiInput<'static, Async>,
    dt: ExtiInput<'static, Async>,
) {
    let mut navigation_rx = NAVIGATION_LOCATION.receiver().unwrap();
    let navigation_tx = NAVIGATION_LOCATION.sender();
    navigation_tx.send(0);

    let mut cv_param_rx = CV_PARAM.receiver().unwrap();
    let cv_param_tx = CV_PARAM.sender();
    cv_param_tx.send(Param::NoCV);

    let mut start = Instant::now();

    loop {
        clk.wait_for_falling_edge().await;
        Timer::after_millis(1).await;
        if clk.is_high() {
            continue;
        }

        if start.elapsed() >= ENCODER_DEBOUNCE {
            let navigation_location = navigation_rx.get().await;
            let dt_state = dt.get_level();
            let change = if dt.is_high() { 1 } else { -1 };

            let is_editing = IS_EDITING.load(Ordering::Relaxed);

            if is_editing {
                if let Some(control_event) = match navigation_location {
                    0 => Some(ControlEvent::Material(change)),
                    1 => Some(ControlEvent::Species(change)),
                    2 => {
                        let cv_param = cv_param_rx.get().await;
                        cv_param_tx.send(cv_param.next_cv_param(change));
                        let _ = DISPLAY_REFRESH.try_send(true);

                        None
                    }
                    _ => None,
                } {
                    CONTROL_BUFFER.send(control_event).await;
                }
            } else {
                navigation_tx.send(
                    ((navigation_location as i8 + change).rem_euclid(NAVIGATION_LOCATION_COUNT))
                        as usize,
                );
                let _ = DISPLAY_REFRESH.try_send(true);
            }
            start = Instant::now();
        }
    }
}

#[embassy_executor::task]
pub async fn encoder_click_handler(mut sw: ExtiInput<'static, Async>) {
    loop {
        sw.wait_for_falling_edge().await;
        IS_EDITING.fetch_xor(true, Ordering::Relaxed);
        let _ = DISPLAY_REFRESH.try_send(true);
        Timer::after(ENCODER_DEBOUNCE).await;
        sw.wait_for_high().await;
        Timer::after(ENCODER_DEBOUNCE).await;
    }
}

const POT_POLL_INTERVAL: Duration = Duration::from_millis(20);
const POT_MAX: u16 = u16::MAX;
const CV_MAX: u16 = 60_970;
const CHANGE_THRESHOLD: f32 = 0.01;

#[embassy_executor::task]
pub async fn pot_and_cv_handler(
    mut adc: Adc<'static, ADC1>,
    mut pot_params: [(Param, AnyAdcChannel<'static, ADC1>); 4],
    mut cv_adc_channel: AnyAdcChannel<'static, ADC1>,
) {
    let mut cv_param_rx = CV_PARAM.receiver().unwrap();

    let mut last_values: [Option<f32>; 4] = [None; 4];
    let mut last_cv_param = Param::NoCV;

    loop {
        let cv_param = cv_param_rx.get().await;
        if cv_param != last_cv_param {
            last_values = [None; 4];
            last_cv_param = cv_param;
        }

        for (i, (param, adc_channel)) in pot_params.iter_mut().enumerate() {
            let cv_value = if *param == cv_param {
                adc.blocking_read(&mut cv_adc_channel, SampleTime::CYCLES64_5) as f32
                    / CV_MAX as f32
            } else {
                0.0
            };
            let pot_value =
                adc.blocking_read(adc_channel, SampleTime::CYCLES64_5) as f32 / POT_MAX as f32;

            let percent = (cv_value + pot_value).min(1.0);

            let changed = match last_values[i] {
                Some(last) => (percent - last).abs() >= CHANGE_THRESHOLD,
                None => true,
            };

            if changed {
                if let Some(control_event) = match param {
                    Param::Temp => Some(ControlEvent::Temp(percent)),
                    Param::Mix => Some(ControlEvent::Mix(percent)),
                    Param::Bandwidth => Some(ControlEvent::Bandwidth(percent)),
                    Param::LfoFreq => Some(ControlEvent::LfoFreq(percent)),
                    _ => None,
                } {
                    CONTROL_BUFFER.send(control_event).await;
                    last_values[i] = Some(percent);
                }
            }
        }

        Timer::after(POT_POLL_INTERVAL).await;
    }
}

const SWITCH_DEBOUNCE: Duration = Duration::from_millis(20);
#[embassy_executor::task]
pub async fn shape_switch_handler(mut pins: [(Waveform, ExtiInput<'static, Async>); 2]) {
    let mut last_shape: Option<Waveform> = None;
    let mut message: String<32> = String::new();

    loop {
        let shape = pins
            .iter()
            .find(|(_, pin)| pin.is_low())
            .map_or(Waveform::Sawtooth, |(shape, _)| *shape);

        if last_shape != Some(shape) {
            message.clear();
            let _ = write!(
                message,
                "raw: d19={} d20={} {:?}",
                pins[0].1.is_low() as u8,
                pins[1].1.is_low() as u8,
                shape
            );
            serial_log(&message);

            CONTROL_BUFFER.send(ControlEvent::Shape(shape)).await;
            last_shape = Some(shape);
        }

        select_array(pins.each_mut().map(|(_, pin)| pin.wait_for_any_edge())).await;
        Timer::after(SWITCH_DEBOUNCE).await;
    }
}

#[embassy_executor::task]
pub async fn control_handler(voice: &'static SharedVoice) {
    let buffer_rx = CONTROL_BUFFER.receiver();

    let mut message: String<32> = String::new();

    loop {
        let control_event = buffer_rx.receive().await;
        message.clear();

        voice.lock(|v: &RefCell<SingingMaterialsVoice>| {
            let mut voice = v.borrow_mut();

            match control_event {
                ControlEvent::Material(value) => match value {
                    1 => {
                        voice.inc_material_index();
                    }
                    -1 => {
                        voice.dec_material_index();
                    }
                    _ => {}
                },
                ControlEvent::Species(value) => match value {
                    1 => {
                        voice.inc_species_index();
                    }
                    -1 => {
                        voice.dec_species_index();
                    }
                    _ => {}
                },
                ControlEvent::Shape(value) => {
                    voice.set_waveform(value);
                    let _ = write!(message, "shape: {:?}", value);
                }
                ControlEvent::Temp(value) => {
                    // TODO: update this when temp is made continuous
                    // for now, just divide the range in thirds
                    let mut temp: u16 = 0;
                    if value >= 0.33 && value <= 0.67 {
                        temp = 300;
                    } else if value >= 0.67 {
                        temp = 600;
                    }

                    voice.set_temp(temp);

                    let _ = write!(message, "temp: {:?}", temp);
                }
                ControlEvent::Mix(value) => {
                    voice.set_mix(value);
                    let _ = write!(message, "mix: {:?}", value);
                }
                ControlEvent::Bandwidth(value) => {
                    voice.set_base_lfo_amp(value);
                    let _ = write!(message, "lfo amp: {:?}", value);
                }
                ControlEvent::LfoFreq(value) => {
                    let value = value * (LFO_FREQ_RANGE.1 - LFO_FREQ_RANGE.0);
                    voice.set_base_lfo_freq(value);
                    let _ = write!(message, "lfo freq: {:?}", value);
                }
            };
        });

        serial_log(&message);

        match control_event {
            ControlEvent::Material(_v) | ControlEvent::Species(_v) => {
                let _ = DISPLAY_REFRESH.try_send(true);
            }
            _ => {}
        }
    }
}

const V_OCT_POLL_INTERVAL: Duration = Duration::from_millis(1000);
const V_OCT_THRESHOLD: u16 = u16::MAX / 1000;
const V_OCT_SCALE: f32 = 0.337; // w/ trimmer 0.316;
const V_OCT_OFFSET: f32 = 1.634; // w/ trimmer 1.685;
#[embassy_executor::task]
pub async fn v_oct_handler(
    mut adc: Adc<'static, ADC2>,
    mut input: AnyAdcChannel<'static, ADC2>,
    voice: &'static SharedVoice,
) {
    let mut last_value: Option<u16> = None;
    let mut message: String<48> = String::new();

    loop {
        let value = adc.blocking_read(&mut input, SampleTime::CYCLES64_5);
        let changed = match last_value {
            Some(last) => value.abs_diff(last) >= V_OCT_THRESHOLD,
            None => true,
        };

        if changed {
            message.clear();
            let adc_volts = value as f32 * 3.3 / u16::MAX as f32;
            let input_volts = (adc_volts - V_OCT_OFFSET) / V_OCT_SCALE;
            let _ = write!(message, "v_oct: {} ({:.3} V)", value, input_volts);
            serial_log(&message);

            voice.lock(|v: &RefCell<SingingMaterialsVoice>| {
                let mut voice = v.borrow_mut();
                voice.set_freq(268.23, 0);
            });

            last_value = Some(value);
        }

        Timer::after(V_OCT_POLL_INTERVAL).await;
    }
}
