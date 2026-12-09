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
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel};
use embassy_time::{Duration, Instant, Timer};
use heapless::String;
use logger::serial_log;

use crate::{SharedVoice, display::DISPLAY_REFRESH};

pub static CONTROL_BUFFER: Channel<CriticalSectionRawMutex, ControlEvent, 16> = Channel::new();

#[derive(Clone, Copy, Debug)]
pub enum Param {
    Material,
    Species,
    Shape,
    Temp,
    Mix,
    Bandwidth,
    LfoFreq,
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

const ENCODER_DEBOUNCE: Duration = Duration::from_millis(250);

#[embassy_executor::task(pool_size = 2)]
pub async fn encoder_rotate_handler(
    param: Param,
    mut clk: ExtiInput<'static, Async>,
    dt: ExtiInput<'static, Async>,
) {
    let mut start = Instant::now();
    let mut last_clk_state = clk.get_level();

    loop {
        clk.wait_for_any_edge().await;
        let clk_state = clk.get_level();

        if last_clk_state != clk_state {
            let dt_state = dt.get_level();

            if let Some(control_event) = match clk_state == dt_state {
                true => match param {
                    Param::Material => Some(ControlEvent::Material(-1)),
                    Param::Species => Some(ControlEvent::Species(-1)),
                    _ => None,
                },
                false => match param {
                    Param::Material => Some(ControlEvent::Material(1)),
                    Param::Species => Some(ControlEvent::Species(1)),
                    _ => None,
                },
            } {
                if start.elapsed() >= ENCODER_DEBOUNCE {
                    CONTROL_BUFFER.send(control_event).await;
                    start = Instant::now();
                }
            }
        }

        last_clk_state = clk_state;
    }
}

const POT_POLL_INTERVAL: Duration = Duration::from_millis(20);
const POT_MAX: u16 = u16::MAX;
const POT_THRESHOLD: u16 = POT_MAX / 100;

#[embassy_executor::task]
pub async fn pot_handler(
    mut adc: Adc<'static, ADC1>,
    mut pot_params: [(Param, AnyAdcChannel<'static, ADC1>); 4],
) {
    let mut last_value: [Option<u16>; 4] = [None, None, None, None];
    let mut message: String<48> = String::new();

    loop {
        for (i, (param, adc_channel)) in pot_params.iter_mut().enumerate() {
            let value = adc.blocking_read(adc_channel, SampleTime::CYCLES64_5);

            let changed = match last_value[i] {
                Some(last) => value.abs_diff(last) >= POT_THRESHOLD,
                None => true,
            };

            if changed {
                let percent = value as f32 / POT_MAX as f32;

                message.clear();
                let _ = write!(message, "pot: {} ({}%)", value, (percent * 100.0) as u32);
                // serial_log(&message);
                if let Some(control_event) = match param {
                    Param::Temp => Some(ControlEvent::Temp(percent)),
                    Param::Mix => Some(ControlEvent::Mix(percent)),
                    Param::Bandwidth => Some(ControlEvent::Bandwidth(percent)),
                    Param::LfoFreq => Some(ControlEvent::LfoFreq(percent)),
                    _ => None,
                } {
                    CONTROL_BUFFER.send(control_event).await;
                    last_value[i] = Some(value);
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
                DISPLAY_REFRESH.send(true).await;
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
