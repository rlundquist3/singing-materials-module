#![no_std]
#![no_main]

mod allocator;
mod audio;
mod controls;
mod display;
mod panic;

extern crate alloc;
use core::{cell::RefCell, slice::from_raw_parts_mut};
use daisy_embassy::{
    default_rcc,
    hal::{
        adc::{Adc, AdcChannel},
        bind_interrupts,
        exti::{self, ExtiInput},
        gpio::Pull,
        i2c::{Config, I2c},
        interrupt,
        interrupt::{InterruptExt, Priority},
        peripherals, usart,
    },
    new_daisy_board,
    sdram::SDRAM_SIZE,
};
use defmt_serial as _;
use dsp_core::{
    buffer_pool::BufferPool, engines::singing_materials::voice::SingingMaterialsVoice,
    oscillator::Waveform,
};
use embassy_executor::{InterruptExecutor, Spawner};
use embassy_sync::blocking_mutex::{Mutex as BlockingMutex, raw::CriticalSectionRawMutex};
use embassy_time::{Delay, Timer};
use logger::{log_handler, serial_log};
use ssd1306::{I2CDisplayInterface, Ssd1306, prelude::*};
use static_cell::StaticCell;

use crate::{
    audio::audio_handler,
    controls::{Param, encoder_rotate_handler, pot_handler, shape_switch_handler},
    display::{DISPLAY_ADDRESS, DISPLAY_REFRESH, Display, display_handler},
};

bind_interrupts!(struct Irqs {
    USART1 => usart::InterruptHandler<peripherals::USART1>;
    EXTI0 => exti::InterruptHandler<interrupt::typelevel::EXTI0>;
    EXTI1 => exti::InterruptHandler<interrupt::typelevel::EXTI1>;
    EXTI2 => exti::InterruptHandler<interrupt::typelevel::EXTI2>;
    EXTI3 => exti::InterruptHandler<interrupt::typelevel::EXTI3>;
    EXTI4 => exti::InterruptHandler<interrupt::typelevel::EXTI4>;
    EXTI9_5 => exti::InterruptHandler<interrupt::typelevel::EXTI9_5>;
    EXTI15_10 => exti::InterruptHandler<interrupt::typelevel::EXTI15_10>;
});

static AUDIO_EXECUTOR: InterruptExecutor = InterruptExecutor::new();

// Interrupt for audio executor
#[interrupt]
fn USART3() {
    unsafe {
        AUDIO_EXECUTOR.on_interrupt();
    }
}

pub type SharedVoice =
    BlockingMutex<CriticalSectionRawMutex, RefCell<SingingMaterialsVoice<'static>>>;
pub static VOICE: StaticCell<
    BlockingMutex<CriticalSectionRawMutex, RefCell<SingingMaterialsVoice>>,
> = StaticCell::new();

#[embassy_executor::main]
async fn main(low_priority_spawner: Spawner) {
    let peripherals = embassy_stm32::init(default_rcc());
    let board = new_daisy_board!(peripherals);

    let mut core_peripherals = cortex_m::Peripherals::take().unwrap();
    let mut sdram = board
        .sdram
        .build(&mut core_peripherals.MPU, &mut core_peripherals.SCB);
    let backing: &'static mut [f32] = unsafe {
        let pointer = sdram.init(&mut Delay) as *mut f32;
        from_raw_parts_mut(pointer, SDRAM_SIZE / core::mem::size_of::<f32>())
    };
    let mut buffer_pool = BufferPool::from_slice(backing);

    // Start logger setup
    let logger: usart::UartTx<'_, embassy_stm32::mode::Blocking> =
        usart::UartTx::new_blocking(peripherals.USART1, board.pins.d13, usart::Config::default())
            .unwrap();
    low_priority_spawner.spawn(log_handler(logger).unwrap());

    serial_log("================================");
    // End logger setup

    // Start audio setup
    let audio_interface = board
        .audio_peripherals
        .prepare_interface(Default::default())
        .await;
    let audio_interface = (audio_interface.start_interface().await).unwrap();

    let voice = VOICE.init(BlockingMutex::new(RefCell::new(
        SingingMaterialsVoice::new(None),
    )));

    interrupt::USART3.set_priority(Priority::P0);
    let audio_executor = AUDIO_EXECUTOR.start(interrupt::USART3);
    audio_executor.spawn(audio_handler(audio_interface, voice).unwrap());

    serial_log("audio initialized");
    // End audio setup

    // Start control setup
    // material encoder
    let _material_sw = ExtiInput::new(board.pins.d1, peripherals.EXTI11, Pull::Up, Irqs);
    let material_clk = ExtiInput::new(board.pins.d2, peripherals.EXTI10, Pull::Up, Irqs);
    let material_dt = ExtiInput::new(board.pins.d3, peripherals.EXTI9, Pull::Up, Irqs);
    low_priority_spawner
        .spawn(encoder_rotate_handler(Param::Material(None), material_clk, material_dt).unwrap());

    // species encoder
    let _species_sw = ExtiInput::new(board.pins.d4, peripherals.EXTI8, Pull::Up, Irqs);
    let species_clk = ExtiInput::new(board.pins.d5, peripherals.EXTI2, Pull::Up, Irqs);
    let species_dt = ExtiInput::new(board.pins.d6, peripherals.EXTI12, Pull::Up, Irqs);
    low_priority_spawner
        .spawn(encoder_rotate_handler(Param::Species(None), species_clk, species_dt).unwrap());

    // shape switch (3PST)
    let sine = ExtiInput::new(board.pins.d19, peripherals.EXTI6, Pull::Up, Irqs);
    let saw = ExtiInput::new(board.pins.d20, peripherals.EXTI1, Pull::Up, Irqs);
    let square = ExtiInput::new(board.pins.d21, peripherals.EXTI4, Pull::Up, Irqs);
    low_priority_spawner.spawn(
        shape_switch_handler([
            (Waveform::Sine, sine),
            (Waveform::Sawtooth, saw),
            (Waveform::Square, square),
        ])
        .unwrap(),
    );

    // pots (temp, mix, bandwidth, lfo freq)
    let temp_pot = board.pins.d15.degrade_adc();
    let mix_pot = board.pins.d16.degrade_adc();
    let bandwidth_pot = board.pins.d17.degrade_adc();
    let lfo_freq_pot = board.pins.d18.degrade_adc();

    let pot_adc = Adc::new(peripherals.ADC1);
    low_priority_spawner.spawn(
        pot_handler(
            pot_adc,
            [
                (Param::Temp(None), temp_pot),
                (Param::Mix(None), mix_pot),
                (Param::Bandwidth(None), bandwidth_pot),
                (Param::LfoFreq(None), lfo_freq_pot),
            ],
        )
        .unwrap(),
    );
    // End control setup

    // Start display setup
    let i2c = I2c::new_blocking(
        peripherals.I2C1,
        board.pins.d11,
        board.pins.d12,
        Config::default(),
    );
    let display_interface = I2CDisplayInterface::new_custom_address(i2c, DISPLAY_ADDRESS);
    let mut display: Display = Ssd1306::new(
        display_interface,
        DisplaySize128x64,
        DisplayRotation::Rotate0,
    )
    .into_buffered_graphics_mode();

    // Retry rather than panic: this panel can NACK a first write and accept the
    // next one, and a dropped init is not worth taking the synth down for.
    for _ in 0..3 {
        if display.init().is_ok() {
            break;
        }

        Timer::after_millis(50).await;
    }

    low_priority_spawner.spawn(display_handler(display, voice).unwrap());
    DISPLAY_REFRESH.send(true).await;
    serial_log("Display Initialized");
    // End display setup
}
