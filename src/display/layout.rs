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
        ascii::{FONT_5X8, FONT_6X10, FONT_7X13},
    },
    pixelcolor::BinaryColor,
    primitives::{Circle, Primitive, PrimitiveStyle, Rectangle},
    text::Text,
};
use embedded_layout::{
    View,
    align::{Align, horizontal, vertical},
    layout::linear::{LinearLayout, spacing},
    object_chain::Chain,
    view_group::Views,
};

use crate::controls::{IS_EDITING, Param};

const LARGE_TEXT_STYLE: MonoTextStyle<'_, BinaryColor> =
    MonoTextStyle::new(&FONT_7X13, BinaryColor::On);
const MED_TEXT_STYLE: MonoTextStyle<'_, BinaryColor> =
    MonoTextStyle::new(&FONT_6X10, BinaryColor::On);
const SMALL_TEXT_STYLE: MonoTextStyle<'_, BinaryColor> =
    MonoTextStyle::new(&FONT_5X8, BinaryColor::On);
const EMPTY_STYLE: PrimitiveStyle<BinaryColor> = PrimitiveStyle::new();
const BORDERED_STYLE: PrimitiveStyle<BinaryColor> = PrimitiveStyle::with_stroke(BinaryColor::On, 1);
const THICK_BORDERED_STYLE: PrimitiveStyle<BinaryColor> =
    PrimitiveStyle::with_stroke(BinaryColor::On, 2);

pub struct Layout {
    display_area: Rectangle,
    material_name: String<16>,
    species: String<8>,
    cv_param: String<12>,
    navigation_location: usize,
    is_editing: bool,
}

impl Layout {
    pub fn new(
        display_area: Rectangle,
        voice: SingingMaterialsVoice,
        cv_param: Param,
        navigation_location: usize,
    ) -> Self {
        let mut material_name: String<16> = String::new();
        let mut species: String<8> = String::new();
        let mut cv_param_str: String<12> = String::new();

        let _ = write!(material_name, "{}", voice.get_material_name());
        let _ = write!(species, "{}", voice.get_current_species());
        let _ = write!(cv_param_str, "{}", cv_param);

        Layout {
            display_area,
            material_name,
            species,
            cv_param: cv_param_str,
            navigation_location,
            is_editing: IS_EDITING.load(Ordering::Relaxed),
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
        let material_text = Text::new(&self.material_name, Point::zero(), LARGE_TEXT_STYLE);
        let material = SelectableItem::new(
            &material_text,
            Size {
                width: 120,
                height: 16,
            },
            self.navigation_location == 0,
            self.is_editing,
        );

        let species_text = Text::new(&self.species, Point::zero(), MED_TEXT_STYLE);
        let species = SelectableItem::new(
            &species_text,
            Size {
                width: 40,
                height: 12,
            },
            self.navigation_location == 1,
            self.is_editing,
        );

        let cv_param_label = Text::new("CV param:", Point::zero(), SMALL_TEXT_STYLE);
        let cv_param_text = Text::new(&self.cv_param, Point::zero(), MED_TEXT_STYLE);
        let cv_param = SelectableItem::new(
            &cv_param_text,
            Size {
                width: 80,
                height: 12,
            },
            self.navigation_location == 2,
            self.is_editing,
        );

        LinearLayout::vertical(
            Chain::new(material)
                .append(species)
                .append(cv_param_label)
                .append(cv_param),
        )
        .with_alignment(horizontal::Center)
        .with_spacing(spacing::DistributeFill(64))
        .arrange()
        .align_to(&self.display_area, horizontal::Center, vertical::Center)
        .draw(target)
    }
}

pub struct SelectableItem<'a> {
    text: &'a Text<'a, MonoTextStyle<'a, BinaryColor>>,
    size: Size,
    selected: bool,
    is_editing: bool,
    position: Point,
}

impl<'a> SelectableItem<'a> {
    pub fn new(
        text: &'a Text<'a, MonoTextStyle<'a, BinaryColor>>,
        size: Size,
        selected: bool,
        is_editing: bool,
    ) -> Self {
        SelectableItem {
            text,
            size,
            selected,
            is_editing,
            position: Point::zero(),
        }
    }

    fn arrange(&self) -> impl View + Drawable<Color = BinaryColor, Output = ()> {
        let style = if self.selected {
            if self.is_editing {
                THICK_BORDERED_STYLE
            } else {
                BORDERED_STYLE
            }
        } else {
            EMPTY_STYLE
        };

        let container = Rectangle::new(Point::zero(), self.size).into_styled(style);

        Chain::new(container)
            .append(
                self.text
                    .align_to(&container, horizontal::Center, vertical::Center),
            )
            .translate(self.position)
    }
}

impl<'a> View for SelectableItem<'a> {
    fn translate_impl(&mut self, by: Point) {
        self.position += by;
    }

    fn bounds(&self) -> Rectangle {
        self.arrange().bounds()
    }
}

impl<'a> Drawable for SelectableItem<'a> {
    type Color = BinaryColor;
    type Output = ();

    fn draw<D>(&self, target: &mut D) -> Result<Self::Output, D::Error>
    where
        D: DrawTarget<Color = Self::Color>,
    {
        self.arrange().draw(target)
    }
}
