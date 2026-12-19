//! Composition effects without Win2D: a Direct2D effect described through
//! `IGraphicsEffectD2D1Interop`, which `Compositor::CreateEffectFactory`
//! turns into a brush. Used to make what shows through the glass more
//! vivid, as Liquid Glass does.

use std::cell::RefCell;
use windows::Foundation::{IPropertyValue, PropertyValue};
use windows::Graphics::Effects::{
    IGraphicsEffect, IGraphicsEffect_Impl, IGraphicsEffectSource, IGraphicsEffectSource_Impl,
};
use windows::UI::Composition::{
    CompositionBrush, CompositionEffectFactory, CompositionEffectSourceParameter, Compositor,
};
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    GRAPHICS_EFFECT_PROPERTY_MAPPING, GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT,
    IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl,
};
use windows::core::*;

/// CLSID_D2D1Saturation.
const SATURATION: GUID = GUID::from_u128(0x5cb2d9cf_327d_459f_a0ce_40c0b2086bf7);

/// Direct2D's Saturation effect: 0 grey, 1 unchanged, up to 2 more vivid.
#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct Saturation {
    name: RefCell<HSTRING>,
    amount: f32,
    source: IGraphicsEffectSource,
}

impl IGraphicsEffect_Impl for Saturation_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(self.name.borrow().clone())
    }

    fn SetName(&self, name: &HSTRING) -> Result<()> {
        *self.name.borrow_mut() = name.clone();
        Ok(())
    }
}

impl IGraphicsEffectSource_Impl for Saturation_Impl {}

impl IGraphicsEffectD2D1Interop_Impl for Saturation_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(SATURATION)
    }

    fn GetNamedPropertyMapping(
        &self,
        name: &PCWSTR,
        index: *mut u32,
        mapping: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> Result<()> {
        if unsafe { name.to_string() }.unwrap_or_default() != "Saturation" {
            return Err(E_INVALIDARG.into());
        }
        unsafe {
            *index = 0;
            *mapping = GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT;
        }
        Ok(())
    }

    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(1)
    }

    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        if index != 0 {
            return Err(E_INVALIDARG.into());
        }
        PropertyValue::CreateSingle(self.amount)?.cast()
    }

    fn GetSource(&self, index: u32) -> Result<IGraphicsEffectSource> {
        if index != 0 {
            return Err(E_INVALIDARG.into());
        }
        Ok(self.source.clone())
    }

    fn GetSourceCount(&self) -> Result<u32> {
        Ok(1)
    }
}

/// Makes brushes that saturate their "input" brush by `amount`: made once,
/// it makes many (the Control Center's grey app icons).
pub fn saturation(c: &Compositor, amount: f32) -> Result<CompositionEffectFactory> {
    let source: IGraphicsEffectSource =
        CompositionEffectSourceParameter::Create(h!("input"))?.cast()?;
    let effect: IGraphicsEffect = Saturation {
        name: RefCell::new(HSTRING::from("saturation")),
        amount,
        source,
    }
    .into();
    c.CreateEffectFactory(&effect)
}

/// `input`, its colors saturated by `amount` (1 leaves them as they are).
pub fn saturated(c: &Compositor, input: &CompositionBrush, amount: f32) -> Result<CompositionBrush> {
    let brush = saturation(c, amount)?.CreateBrush()?;
    brush.SetSourceParameter(h!("input"), input)?;
    brush.cast()
}
