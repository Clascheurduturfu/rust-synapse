//! Embedded Razer Synapse production artwork loaded lazily as egui textures.
//!
//! All PNGs live under `assets/devices/` and carry transparent alpha channels.

use std::collections::HashMap;

use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use rsyn_core::registry::{
    PID_HUNTSMAN_V2, PID_NAGA_TRINITY, PID_NARI, PID_NARI_ULTIMATE, PID_NARI_ULTIMATE_WIRED,
    PID_NARI_WIRED, PID_VIPER_MINI,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DeviceAsset {
    NagaTop,
    NagaBtn12Overlay,
    NagaBtn2Overlay,
    NagaBtn7Overlay,
    NagaSide2,
    NagaSide7,
    NagaSide12,
    ViperMini,
    HuntsmanV2,
    NariUltimate,
}

impl DeviceAsset {
    fn bytes(self) -> &'static [u8] {
        match self {
            Self::NagaTop => include_bytes!("../../../assets/devices/naga-trinity/prd-3x.png"),
            Self::NagaBtn12Overlay => include_bytes!("../../../assets/devices/naga-trinity/button0-3x.png"),
            Self::NagaBtn2Overlay => include_bytes!("../../../assets/devices/naga-trinity/button1-3x.png"),
            Self::NagaBtn7Overlay => include_bytes!("../../../assets/devices/naga-trinity/button2-3x.png"),
            Self::NagaSide2 => include_bytes!("../../../assets/devices/naga-trinity/prd-sideview-1-3x.png"),
            Self::NagaSide7 => include_bytes!("../../../assets/devices/naga-trinity/prd-sideview-2-3x.png"),
            Self::NagaSide12 => include_bytes!("../../../assets/devices/naga-trinity/prd-sideview-3-3x.png"),
            Self::ViperMini => include_bytes!("../../../assets/devices/viper-mini.png"),
            Self::HuntsmanV2 => include_bytes!("../../../assets/devices/huntsman-v2.png"),
            Self::NariUltimate => include_bytes!("../../../assets/devices/nari-ultimate.png"),
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::NagaTop => "naga_top",
            Self::NagaBtn12Overlay => "naga_btn12_overlay",
            Self::NagaBtn2Overlay => "naga_btn2_overlay",
            Self::NagaBtn7Overlay => "naga_btn7_overlay",
            Self::NagaSide2 => "naga_side2",
            Self::NagaSide7 => "naga_side7",
            Self::NagaSide12 => "naga_side12",
            Self::ViperMini => "viper_mini",
            Self::HuntsmanV2 => "huntsman_v2",
            Self::NariUltimate => "nari_ultimate",
        }
    }
}

/// Maps a known Razer USB PID to its primary product render asset.
pub fn main_asset_for_pid(pid: u16) -> Option<DeviceAsset> {
    match pid {
        PID_NAGA_TRINITY => Some(DeviceAsset::NagaTop),
        PID_VIPER_MINI => Some(DeviceAsset::ViperMini),
        PID_HUNTSMAN_V2 => Some(DeviceAsset::HuntsmanV2),
        PID_NARI_ULTIMATE | PID_NARI_ULTIMATE_WIRED | PID_NARI | PID_NARI_WIRED => {
            Some(DeviceAsset::NariUltimate)
        }
        _ => None,
    }
}

#[derive(Default)]
pub struct AssetCache {
    textures: HashMap<DeviceAsset, TextureHandle>,
}

impl AssetCache {
    pub fn get(&mut self, ctx: &Context, asset: DeviceAsset) -> Option<TextureHandle> {
        if let Some(h) = self.textures.get(&asset) {
            return Some(h.clone());
        }
        let img = image::load_from_memory_with_format(asset.bytes(), image::ImageFormat::Png).ok()?;
        let rgba = img.to_rgba8();
        let size = [rgba.width() as usize, rgba.height() as usize];
        let ci = ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
        let handle = ctx.load_texture(asset.key(), ci, TextureOptions::LINEAR);
        self.textures.insert(asset, handle.clone());
        Some(handle)
    }
}
