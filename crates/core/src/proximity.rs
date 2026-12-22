//! Parser for Apple's "proximity pairing" Continuity message (type `0x07`).
//!
//! Input is the manufacturer-data payload *after* the 2-byte company ID
//! (Windows' `BluetoothLEManufacturerData::Data` already strips it).
//!
//! ```text
//! off  field
//!  0   message type          0x07
//!  1   remaining length      0x19 (25) on current firmware
//!  2   prefix / paired flag
//!  3-4 model ID              little-endian
//!  5   status bits           see below
//!  6   pod batteries         two nibbles, order depends on status bit 0x20
//!  7   charging (hi nibble) + case battery (lo nibble)
//!  8   lid byte              open/close counter, bit 0x08 set = closed
//!  9   color
//! 10   ?
//! 11.. encrypted block       needs the key obtained over AAP (phase 3)
//! ```
//!
//! Battery nibbles are 0..=10 (×10 %), 0xF = not available.
//!
//! The protocol has no "left" and "right", only the bud that is broadcasting
//! and the other one. Status bit 0x20 says the broadcaster is the left bud.
//! The broadcaster is the LOW battery nibble, charging bit 0x1 and in-ear bit
//! 0x02; the other bud is the HIGH nibble, charging bit 0x2 and in-ear bit 0x08.
//!
//! These field meanings were cross-checked against AirPodsDesktop's
//! `AppleCP.h` (facts only, no code copied).

use crate::model::Model;

pub const MSG_TYPE_PROXIMITY_PAIRING: u8 = 0x07;
const MIN_LEN: usize = 10;

/// A battery reading in 10 % steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    /// 0..=100, in steps of 10.
    pub percent: u8,
    pub charging: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PodsStatus {
    pub model: Model,
    pub left: Option<Battery>,
    pub right: Option<Battery>,
    pub case: Option<Battery>,
    pub left_in_ear: bool,
    pub right_in_ear: bool,
    /// Only meaningful while a pod is in the case.
    pub lid_open: bool,
    /// True if the left pod sent this advertisement.
    pub broadcaster_is_left: bool,
    pub color: u8,
}

impl PodsStatus {
    /// Whether both would look the same on screen. Which bud broadcast is
    /// ignored: it alternates and is not shown.
    pub fn looks_like(&self, other: &PodsStatus) -> bool {
        PodsStatus { broadcaster_is_left: other.broadcaster_is_left, ..self.clone() } == *other
    }

    /// The lowest bud battery, used for the tray icon.
    pub fn lowest_bud(&self) -> Option<u8> {
        [self.left, self.right]
            .into_iter()
            .flatten()
            .map(|b| b.percent)
            .min()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    NotProximityPairing(u8),
    TooShort(usize),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotProximityPairing(t) => write!(f, "message type 0x{t:02X} is not proximity pairing"),
            Self::TooShort(n) => write!(f, "payload is {n} bytes, need at least {MIN_LEN}"),
        }
    }
}

impl std::error::Error for ParseError {}

fn battery(nibble: u8, charging: bool) -> Option<Battery> {
    (nibble <= 10).then(|| Battery {
        percent: nibble * 10,
        charging,
    })
}

pub fn parse_proximity_pairing(data: &[u8]) -> Result<PodsStatus, ParseError> {
    let Some(&ty) = data.first() else {
        return Err(ParseError::TooShort(0));
    };
    if ty != MSG_TYPE_PROXIMITY_PAIRING {
        return Err(ParseError::NotProximityPairing(ty));
    }
    if data.len() < MIN_LEN {
        return Err(ParseError::TooShort(data.len()));
    }

    let model = Model::from_id(u16::from_le_bytes([data[3], data[4]]));
    let status = data[5];
    let pods = data[6];
    let charge = data[7] >> 4;
    let case_nibble = data[7] & 0x0F;
    let lid = data[8];

    let broadcaster_is_left = status & 0x20 != 0;
    // Low nibble = the broadcasting pod, high nibble = the other one.
    let (left_n, right_n) = if broadcaster_is_left {
        (pods & 0x0F, pods >> 4)
    } else {
        (pods >> 4, pods & 0x0F)
    };
    let (left_chg, right_chg) = if broadcaster_is_left {
        (charge & 0b0001 != 0, charge & 0b0010 != 0)
    } else {
        (charge & 0b0010 != 0, charge & 0b0001 != 0)
    };
    let case_chg = charge & 0b0100 != 0;

    // 0x02 = this pod in ear, 0x08 = other pod in ear.
    let this_in_ear = status & 0x02 != 0;
    let other_in_ear = status & 0x08 != 0;
    let (left_in_ear, right_in_ear) = if broadcaster_is_left {
        (this_in_ear, other_in_ear)
    } else {
        (other_in_ear, this_in_ear)
    };
    // A charging pod is in the case; its in-ear bit can be set anyway.
    let (left_in_ear, right_in_ear) = (left_in_ear && !left_chg, right_in_ear && !right_chg);

    let (left, right, case) = if model.is_single_battery() {
        // Headphones: the broadcaster's slot, or the other if that is empty.
        let own = battery(pods & 0x0F, charge & 0b0001 != 0);
        (own.or_else(|| battery(pods >> 4, charge & 0b0010 != 0)), None, None)
    } else {
        (
            battery(left_n, left_chg),
            battery(right_n, right_chg),
            battery(case_nibble, case_chg),
        )
    };

    Ok(PodsStatus {
        model,
        left,
        right,
        case,
        left_in_ear,
        right_in_ear,
        lid_open: lid & 0x08 == 0,
        broadcaster_is_left,
        color: data[9],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a 27-byte payload with the given interesting bytes.
    fn payload(model: [u8; 2], status: u8, pods: u8, charge_case: u8, lid: u8) -> Vec<u8> {
        let mut v = vec![0x07, 0x19, 0x01, model[0], model[1], status, pods, charge_case, lid, 0x00, 0x00];
        v.extend_from_slice(&[0xAA; 16]);
        v
    }

    /// Captured from real AirPods Pro (worn, case away) with freakypods-dump.
    #[test]
    fn real_capture_airpods_pro_worn() {
        let raw = [
            0x07, 0x19, 0x01, 0x27, 0x20, 0x0B, 0x77, 0x8F, 0x11, 0x00, 0x05, //
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // encrypted block, blanked: may identify the owner
        ];
        let s = parse_proximity_pairing(&raw).unwrap();
        assert_eq!(s.model, Model::AirPodsPro3);
        assert_eq!(s.left, Some(Battery { percent: 70, charging: false }));
        assert_eq!(s.right, Some(Battery { percent: 70, charging: false }));
        assert_eq!(s.case, None);
        assert!(s.left_in_ear && s.right_in_ear);
    }

    #[test]
    fn rejects_other_message_types() {
        assert_eq!(parse_proximity_pairing(&[0x10, 0x05]), Err(ParseError::NotProximityPairing(0x10)));
        assert_eq!(parse_proximity_pairing(&[]), Err(ParseError::TooShort(0)));
        assert_eq!(parse_proximity_pairing(&[0x07, 0x19, 0x01]), Err(ParseError::TooShort(3)));
    }

    #[test]
    fn left_broadcaster_is_low_nibble() {
        // Pro, left broadcasting: low nibble = left 60%, high = right 80%.
        let s = parse_proximity_pairing(&payload([0x0E, 0x20], 0x20, 0x86, 0x45, 0x08)).unwrap();
        assert_eq!(s.model, Model::AirPodsPro);
        assert!(s.broadcaster_is_left);
        assert_eq!(s.left, Some(Battery { percent: 60, charging: false }));
        assert_eq!(s.right, Some(Battery { percent: 80, charging: false }));
        assert_eq!(s.case, Some(Battery { percent: 50, charging: true }));
        assert!(!s.lid_open);
    }

    #[test]
    fn right_broadcaster_is_low_nibble() {
        // Right broadcasting: low nibble and charge bit 0b0001 are both right.
        let s = parse_proximity_pairing(&payload([0x14, 0x20], 0x00, 0x86, 0x1A, 0x00)).unwrap();
        assert_eq!(s.model, Model::AirPodsPro2);
        assert!(!s.broadcaster_is_left);
        assert_eq!(s.left, Some(Battery { percent: 80, charging: false }));
        assert_eq!(s.right, Some(Battery { percent: 60, charging: true }));
        assert_eq!(s.case, Some(Battery { percent: 100, charging: false }));
        assert!(s.lid_open);
    }

    #[test]
    fn unavailable_nibbles_are_none() {
        let s = parse_proximity_pairing(&payload([0x0E, 0x20], 0x20, 0xF7, 0x0F, 0x00)).unwrap();
        assert_eq!(s.left.map(|b| b.percent), Some(70));
        assert_eq!(s.right, None);
        assert_eq!(s.case, None);
        assert_eq!(s.lowest_bud(), Some(70));
    }

    #[test]
    fn in_ear_bits_follow_broadcaster() {
        let s = parse_proximity_pairing(&payload([0x0E, 0x20], 0x20 | 0x02, 0x55, 0x05, 0)).unwrap();
        assert!(s.left_in_ear && !s.right_in_ear);
        let s = parse_proximity_pairing(&payload([0x0E, 0x20], 0x02, 0x55, 0x05, 0)).unwrap();
        assert!(!s.left_in_ear && s.right_in_ear);
    }

    #[test]
    fn charging_pod_is_never_in_ear() {
        // Left broadcasting, both in-ear bits set, but left is charging.
        let s = parse_proximity_pairing(&payload([0x0E, 0x20], 0x20 | 0x0A, 0x55, 0x15, 0)).unwrap();
        assert!(!s.left_in_ear && s.right_in_ear);
    }

    #[test]
    fn max_has_single_battery() {
        // Whichever slot is filled, and whichever side claims to broadcast.
        for (status, pods) in [(0x20, 0xF9), (0x20, 0x9F), (0x00, 0xF9), (0x00, 0x9F)] {
            let s = parse_proximity_pairing(&payload([0x0A, 0x20], status, pods, 0x00, 0)).unwrap();
            assert_eq!(s.model, Model::AirPodsMax);
            assert_eq!(s.left.map(|b| b.percent), Some(90));
            assert_eq!(s.right, None);
            assert_eq!(s.case, None);
        }
    }

    #[test]
    fn unknown_model_is_preserved() {
        let s = parse_proximity_pairing(&payload([0x34, 0x12], 0x20, 0x55, 0x05, 0)).unwrap();
        assert_eq!(s.model, Model::Unknown(0x1234));
    }
}
