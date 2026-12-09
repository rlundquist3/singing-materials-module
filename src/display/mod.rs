use core::cell::RefCell;

use dsp_core::engines::singing_materials::voice::SingingMaterialsVoice;
use embassy_stm32::{
    i2c::{I2c, Master},
    mode::Blocking,
};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel, watch::Watch};
use embassy_time::Timer;
use embedded_graphics::prelude::*;
use ssd1306::{Ssd1306, prelude::*};

use crate::{
    SharedVoice,
    controls::{CV_PARAM, NAVIGATION_LOCATION},
    display::layout::Layout,
};

mod layout;

pub const DISPLAY_ADDRESS: u8 = 0x3D;

/// The display is the only device on I2C1, so it owns the bus outright
/// (no shared-bus mutex like hardware-synth-interface needs).
pub type DisplayI2c = I2c<'static, Blocking, Master>;

pub type Display = Ssd1306<
    I2CInterface<DisplayI2c>,
    DisplaySize128x64,
    ssd1306::mode::BufferedGraphicsMode<DisplaySize128x64>,
>;
pub type DisplayError = <Display as DrawTarget>::Error;

pub static DISPLAY_REFRESH: Channel<CriticalSectionRawMutex, bool, 2> = Channel::new();

#[embassy_executor::task]
pub async fn display_handler(mut display: Display, voice: &'static SharedVoice) {
    let display_area = display.bounding_box();
    let mut navigation_rx = NAVIGATION_LOCATION.receiver().unwrap();

    let mut cv_param_rx = CV_PARAM.receiver().unwrap();

    loop {
        let _ = DISPLAY_REFRESH.receive().await;
        display.clear_buffer();

        let navigation_location = navigation_rx.get().await;
        let cv_param = cv_param_rx.get().await;

        let voice_clone = voice.lock(|v: &RefCell<SingingMaterialsVoice>| v.borrow().clone());

        let _d = Layout::new(display_area, voice_clone, cv_param, navigation_location)
            .draw(&mut display);

        if display.flush().is_err() {
            Timer::after_millis(2).await;
            display.flush().ok();
        }
    }
}
