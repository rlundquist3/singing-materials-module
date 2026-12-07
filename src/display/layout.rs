use core::fmt::Write;
use core::sync::atomic::Ordering;
use heapless::String;

use dsp_core::engines::singing_materials::voice::SingingMaterialsVoice;
use embedded_graphics::{
    Drawable,
    draw_target::DrawTarget,
    geometry::{Point, Size},
    mono_font::{
        MonoTextStyle,
        ascii::{FONT_6X10, FONT_9X18},
    },
    pixelcolor::BinaryColor,
    primitives::{Circle, Primitive, Rectangle},
    text::Text,
};
use embedded_layout::{
    align::{Align, horizontal, vertical},
    layout::linear::{LinearLayout, spacing},
    object_chain::Chain,
    view_group::Views,
};

pub struct Layout {
    display_area: Rectangle,
    material_name: String<16>,
    species: String<8>,
}

impl Layout {
    pub fn new(display_area: Rectangle, voice: SingingMaterialsVoice) -> Self {
        let mut material_name: String<16> = String::new();
        let mut species: String<8> = String::new();

        let _ = write!(material_name, "{}", voice.get_material_name());
        let _ = write!(species, "{}", voice.get_current_species());

        Layout {
            display_area,
            material_name,
            species,
        }
    }
}

impl Drawable for Layout {
    type Color = BinaryColor;
    type Output = ();

    fn draw<D>(&self, target: &mut D) -> Result<Self::Output, D::Error>
    where
        D: DrawTarget<Color = Self::Color>,
    {
        let material_text_style: MonoTextStyle<'_, BinaryColor> =
            MonoTextStyle::new(&FONT_9X18, BinaryColor::On);
        let material_text = Text::new(&self.material_name, Point::zero(), material_text_style);

        let species_text_style: MonoTextStyle<'_, BinaryColor> =
            MonoTextStyle::new(&FONT_6X10, BinaryColor::On);
        let species_text = Text::new(&self.species, Point::zero(), species_text_style);

        LinearLayout::vertical(Chain::new(material_text).append(species_text))
            .with_alignment(horizontal::Center)
            .with_spacing(spacing::DistributeFill(28))
            .arrange()
            .align_to(&self.display_area, horizontal::Center, vertical::Center)
            .draw(target)
    }
}
