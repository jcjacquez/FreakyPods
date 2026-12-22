//! Device model IDs as they appear in proximity-pairing advertisements.
//!
//! The ID is bytes 3..5 of the payload read little-endian (the raw bytes for
//! AirPods Pro are `0E 20`, so the ID is `0x200E`). The table comes from
//! public community reverse-engineering (OpenPods, AirPodsDesktop,
//! LibrePods); unknown IDs are kept as [`Model::Unknown`] so nothing is lost.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Model {
    AirPods1,
    AirPods2,
    AirPods3,
    AirPods4,
    AirPods4Anc,
    AirPodsPro,
    AirPodsPro2,
    AirPodsPro2UsbC,
    AirPodsPro3,
    AirPodsMax,
    AirPodsMaxUsbC,
    PowerbeatsPro,
    BeatsFitPro,
    Unknown(u16),
}

impl Model {
    pub fn from_id(id: u16) -> Self {
        match id {
            0x2002 => Self::AirPods1,
            0x200F => Self::AirPods2,
            0x2013 => Self::AirPods3,
            // UNVERIFIED: the AirPods 4 and Max (USB-C) IDs are from less
            // well-established sources; confirm with `freakypods --dump`.
            0x2019 => Self::AirPods4,
            0x201B => Self::AirPods4Anc,
            0x200E => Self::AirPodsPro,
            0x2014 => Self::AirPodsPro2,
            0x2024 => Self::AirPodsPro2UsbC,
            // UNVERIFIED name: 0x2027 was captured from real AirPods Pro in
            // 2026-12 and is not in older tables, so it is assumed to be Pro 3.
            0x2027 => Self::AirPodsPro3,
            0x200A => Self::AirPodsMax,
            0x201F => Self::AirPodsMaxUsbC,
            0x200B => Self::PowerbeatsPro,
            0x2012 => Self::BeatsFitPro,
            other => Self::Unknown(other),
        }
    }

    /// Over-ear headphones report a single battery (we surface it as "left").
    pub fn is_single_battery(self) -> bool {
        matches!(self, Self::AirPodsMax | Self::AirPodsMaxUsbC)
    }

    /// Listening modes the model supports, in the order shown in the UI.
    /// Models without active noise control return an empty list.
    pub fn noise_modes(self) -> &'static [crate::aap::NoiseMode] {
        use crate::aap::NoiseMode::*;
        match self {
            Self::AirPodsPro2 | Self::AirPodsPro2UsbC | Self::AirPodsPro3 | Self::AirPods4Anc => {
                &[Off, NoiseCancellation, Transparency, Adaptive]
            }
            Self::AirPodsPro | Self::AirPodsMax | Self::AirPodsMaxUsbC | Self::BeatsFitPro => {
                &[Off, NoiseCancellation, Transparency]
            }
            _ => &[],
        }
    }

    /// Whether conversation awareness exists on this model.
    pub fn has_conversation_awareness(self) -> bool {
        matches!(self, Self::AirPodsPro2 | Self::AirPodsPro2UsbC | Self::AirPodsPro3 | Self::AirPods4Anc)
    }

    pub fn has_case(self) -> bool {
        !self.is_single_battery()
    }

    pub fn display_name(self) -> String {
        match self {
            Self::AirPods1 => "AirPods (1st gen)".into(),
            Self::AirPods2 => "AirPods (2nd gen)".into(),
            Self::AirPods3 => "AirPods (3rd gen)".into(),
            Self::AirPods4 => "AirPods 4".into(),
            Self::AirPods4Anc => "AirPods 4 (ANC)".into(),
            Self::AirPodsPro => "AirPods Pro".into(),
            Self::AirPodsPro2 => "AirPods Pro 2".into(),
            Self::AirPodsPro2UsbC => "AirPods Pro 2 (USB-C)".into(),
            Self::AirPodsPro3 => "AirPods Pro 3".into(),
            Self::AirPodsMax => "AirPods Max".into(),
            Self::AirPodsMaxUsbC => "AirPods Max (USB-C)".into(),
            Self::PowerbeatsPro => "Powerbeats Pro".into(),
            Self::BeatsFitPro => "Beats Fit Pro".into(),
            Self::Unknown(id) => format!("Unknown model 0x{id:04X}"),
        }
    }
}
