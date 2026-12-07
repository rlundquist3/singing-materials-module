use core::{
    cell::RefCell,
    sync::atomic::{AtomicBool, Ordering},
};
use daisy_embassy::hal::{exti::ExtiInput, mode::Async};
use dsp_core::engines::singing_materials::voice::SingingMaterialsVoice;
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel};
use embassy_time::{Duration, Instant, Timer};

use crate::{SharedVoice, display::DISPLAY_REFRESH};

const DEBOUNCE: Duration = Duration::from_millis(250);

pub static CONTROL_BUFFER: Channel<CriticalSectionRawMutex, ControlEvent, 16> = Channel::new();

pub enum EncoderParam {
    Material,
    Species,
}

#[derive(Debug)]
pub enum ControlEvent {
    MaterialClockwise,
    MaterialCounterclockwise,
    SpeciesClockwise,
    SpeciesCounterclockwise,
}

#[embassy_executor::task]
pub async fn encoder_rotate_handler(
    encoder: EncoderParam,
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

            let encoder_event = match clk_state == dt_state {
                true => match encoder {
                    EncoderParam::Material => ControlEvent::MaterialCounterclockwise,
                    EncoderParam::Species => ControlEvent::SpeciesCounterclockwise,
                },
                false => match encoder {
                    EncoderParam::Material => ControlEvent::MaterialClockwise,
                    EncoderParam::Species => ControlEvent::SpeciesClockwise,
                },
            };

            if start.elapsed() >= DEBOUNCE {
                CONTROL_BUFFER.send(encoder_event).await;
                start = Instant::now();
            }
        }

        last_clk_state = clk_state;
    }
}

#[embassy_executor::task]
pub async fn control_handler(voice: &'static SharedVoice) {
    let buffer_rx = CONTROL_BUFFER.receiver();

    loop {
        let control_event = buffer_rx.receive().await;

        voice.lock(|v: &RefCell<SingingMaterialsVoice>| {
            let mut voice = v.borrow_mut();

            match control_event {
                ControlEvent::MaterialClockwise => {
                    voice.inc_material_index();
                }
                ControlEvent::MaterialCounterclockwise => {
                    voice.dec_material_index();
                }
                ControlEvent::SpeciesClockwise => {
                    voice.inc_species_index();
                }
                ControlEvent::SpeciesCounterclockwise => {
                    voice.dec_species_index();
                }
            }
        });

        match control_event {
            ControlEvent::MaterialClockwise
            | ControlEvent::MaterialCounterclockwise
            | ControlEvent::SpeciesClockwise
            | ControlEvent::SpeciesCounterclockwise => {
                DISPLAY_REFRESH.send(true).await;
            }
            _ => {}
        }
    }
}
