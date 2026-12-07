use core::cell::RefCell;

use daisy_embassy::audio::{HALF_DMA_BUFFER_LENGTH, Interface, Running};
use dsp_core::{engines::singing_materials::voice::SingingMaterialsVoice, utils::f32_to_sample};

use crate::SharedVoice;

#[embassy_executor::task]
pub async fn audio_handler(
    mut interface: Interface<'static, Running>,
    voice: &'static SharedVoice,
) {
    loop {
        let _ = interface
            .start_callback(|_input, output| {
                voice.lock(|v: &RefCell<SingingMaterialsVoice>| {
                    audio_output(&mut v.borrow_mut(), output);
                });
            })
            .await;
    }
}

fn audio_output(voice: &mut SingingMaterialsVoice, output: &mut [u32]) {
    let mut buf = [0; HALF_DMA_BUFFER_LENGTH];

    buf.chunks_mut(2).for_each(|chunk| {
        let sample = f32_to_sample(voice.next().unwrap_or(0.0));
        chunk[0] = sample;
        chunk[1] = sample;
    });

    output.copy_from_slice(&buf);
}
