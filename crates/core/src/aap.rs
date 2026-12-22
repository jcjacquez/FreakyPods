//! AAP (Apple Accessory Protocol): the control channel AirPods speak over a
//! classic-Bluetooth L2CAP channel on PSM `0x1001`.
//!
//! This module only builds and parses bytes; it never touches Bluetooth.
//! On Windows the channel itself needs a kernel driver (see the README), so
//! the app talks to it through a transport and this code stays testable.
//!
//! Byte layouts follow the community reverse-engineering notes published by
//! the LibrePods project (`docs/AAP Definitions.md`, written against AirPods
//! Pro 2 firmware). This is an independent implementation of those facts, not
//! a copy of LibrePods code. Items marked UNVERIFIED were documented only for
//! some models or only on macOS.

use crate::{Battery, Model, PodsStatus};

/// L2CAP PSM of the AAP channel.
pub const PSM: u16 = 0x1001;

/// Must be sent first; the AirPods ignore everything until they see it.
pub const HANDSHAKE: [u8; 16] = [0x00, 0x00, 0x04, 0x00, 0x01, 0x00, 0x02, 0x00, 0, 0, 0, 0, 0, 0, 0, 0];

/// Enables Adaptive Transparency and conversation awareness during playback.
/// UNVERIFIED beyond AirPods Pro 2 (captured from macOS).
pub const ENABLE_FEATURES: [u8; 14] = [0x04, 0x00, 0x04, 0x00, 0x4D, 0x00, 0xFF, 0x00, 0, 0, 0, 0, 0, 0];

/// Subscribes to battery, ear detection, noise mode, conversation awareness...
/// The variant ending `FE FF`, captured from macOS, gets no battery reports
/// from AirPods Pro 3.
pub const REQUEST_NOTIFICATIONS: [u8; 10] = [0x04, 0x00, 0x04, 0x00, 0x0F, 0x00, 0xFF, 0xFF, 0xFF, 0xFF];

const HEADER: [u8; 4] = [0x04, 0x00, 0x04, 0x00];

const OP_BATTERY: u16 = 0x0004;
const OP_EAR_DETECTION: u16 = 0x0006;
const OP_CONTROL: u16 = 0x0009;
const OP_SPEECH: u16 = 0x004B;

const ID_NOISE_MODE: u8 = 0x0D;
const ID_CONVERSATION_AWARENESS: u8 = 0x28;

/// The listening mode, as encoded on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum NoiseMode {
    Off = 0x01,
    NoiseCancellation = 0x02,
    Transparency = 0x03,
    Adaptive = 0x04,
}

impl NoiseMode {
    pub const ALL: [NoiseMode; 4] = [Self::Off, Self::NoiseCancellation, Self::Transparency, Self::Adaptive];

    pub fn from_byte(b: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|m| *m as u8 == b)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::NoiseCancellation => "Noise Cancellation",
            Self::Transparency => "Transparency",
            Self::Adaptive => "Adaptive",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::NoiseCancellation => "ANC",
            Self::Transparency => "Transp.",
            Self::Adaptive => "Adaptive",
        }
    }
}

fn control(identifier: u8, data1: u8) -> [u8; 11] {
    [0x04, 0x00, 0x04, 0x00, 0x09, 0x00, identifier, data1, 0x00, 0x00, 0x00]
}

/// Packet that switches the listening mode. The AirPods echo it back.
pub fn set_noise_mode(mode: NoiseMode) -> [u8; 11] {
    control(ID_NOISE_MODE, mode as u8)
}

/// Packet that turns conversation awareness on or off.
/// UNVERIFIED beyond AirPods Pro 2.
pub fn set_conversation_awareness(on: bool) -> [u8; 11] {
    control(ID_CONVERSATION_AWARENESS, if on { 0x01 } else { 0x02 })
}

/// Which part of the AirPods a battery reading is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Component {
    Left,
    Right,
    Case,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChargeStatus {
    Unknown,
    Charging,
    Discharging,
    Disconnected,
}

/// Exact (1 %) battery from AAP, unlike the 10 % steps in BLE adverts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComponentBattery {
    pub component: Component,
    /// `None` when the AirPods do not know it either.
    pub percent: Option<u8>,
    pub status: ChargeStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EarState {
    InEar,
    OutOfEar,
    InCase,
    Unknown(u8),
}

impl EarState {
    fn from_byte(b: u8) -> Self {
        match b {
            0x00 => Self::InEar,
            0x01 => Self::OutOfEar,
            0x02 => Self::InCase,
            other => Self::Unknown(other),
        }
    }
}

/// Something the AirPods told us.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    NoiseMode(NoiseMode),
    ConversationAwareness(bool),
    Battery(Vec<ComponentBattery>),
    /// Primary and secondary bud. Which one is left is not in this packet.
    EarDetection { primary: EarState, secondary: EarState },
    /// Conversation awareness volume level: 1-2 speaking ... 8-9 normal.
    Speech { level: u8 },
    /// A well-formed packet we do not decode yet.
    Other { opcode: u16, payload: Vec<u8> },
}

/// Parse one AAP packet. Returns `None` for anything that is not a
/// well-formed `04 00 04 00` packet (including the handshake reply).
pub fn parse(packet: &[u8]) -> Option<Message> {
    if packet.len() < 6 || packet[..4] != HEADER {
        return None;
    }
    let opcode = u16::from_le_bytes([packet[4], packet[5]]);
    let body = &packet[6..];

    match opcode {
        OP_CONTROL if body.len() >= 2 => match body[0] {
            ID_NOISE_MODE => NoiseMode::from_byte(body[1]).map(Message::NoiseMode),
            ID_CONVERSATION_AWARENESS => match body[1] {
                0x01 => Some(Message::ConversationAwareness(true)),
                0x02 => Some(Message::ConversationAwareness(false)),
                _ => None,
            },
            _ => Some(Message::Other { opcode, payload: body.to_vec() }),
        },
        OP_BATTERY => parse_battery(body).map(Message::Battery),
        OP_EAR_DETECTION if body.len() >= 2 => Some(Message::EarDetection {
            primary: EarState::from_byte(body[0]),
            secondary: EarState::from_byte(body[1]),
        }),
        // 04 00 04 00 4B 00 02 00 01 [level]
        OP_SPEECH if body.len() >= 4 => Some(Message::Speech { level: body[3] }),
        _ => Some(Message::Other { opcode, payload: body.to_vec() }),
    }
}

/// `[count] ([component] 01 [level] [status] 01) * count`
fn parse_battery(body: &[u8]) -> Option<Vec<ComponentBattery>> {
    let (&count, rest) = body.split_first()?;
    let entries = rest.chunks_exact(5).take(count as usize);
    if entries.len() != count as usize {
        return None;
    }
    let mut out = Vec::with_capacity(count as usize);
    for e in entries {
        let component = match e[0] {
            0x04 => Component::Left,
            0x02 => Component::Right,
            0x08 => Component::Case,
            _ => continue,
        };
        let status = match e[3] {
            0x01 => ChargeStatus::Charging,
            0x02 => ChargeStatus::Discharging,
            0x04 => ChargeStatus::Disconnected,
            _ => ChargeStatus::Unknown,
        };
        out.push(ComponentBattery { component, percent: Some(e[2]).filter(|p| *p <= 100), status });
    }
    Some(out)
}

/// What we know about the connected AirPods, kept up to date from the messages
/// they send. Start a new one whenever the channel opens or closes.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Session {
    pub noise_mode: Option<NoiseMode>,
    pub conversation_awareness: Option<bool>,
    model: Option<Model>,
    left: Option<Battery>,
    right: Option<Battery>,
    case: Option<Battery>,
    worn: Option<u8>,
}

impl Session {
    /// A session with connected AirPods of this model.
    pub fn new(model: Option<Model>) -> Self {
        Session { model, ..Self::default() }
    }

    /// How many buds are in an ear, if the AirPods have told us.
    pub fn worn(&self) -> Option<u8> {
        self.worn
    }

    /// The best status we can show: what the AirPods report over the channel
    /// where we have it, and their broadcast for the rest.
    pub fn status(&self, broadcast: Option<&PodsStatus>) -> Option<PodsStatus> {
        let Some(model) = self.model.filter(|_| self.left.is_some() || self.right.is_some()) else {
            return broadcast.cloned();
        };
        // A broadcast from another model is somebody else's AirPods.
        let mut s = broadcast.filter(|b| b.model == model).cloned().unwrap_or(PodsStatus {
            model,
            left: None,
            right: None,
            case: None,
            left_in_ear: false,
            right_in_ear: false,
            lid_open: false,
            broadcaster_is_left: false,
            color: 0,
        });
        s.left = self.left.or(s.left);
        s.right = self.right.or(s.right);
        s.case = self.case.or(s.case);
        // With one bud in, the channel does not say which, so that comes from
        // the broadcast, which may take a moment to catch up.
        if let Some(n @ (0 | 2)) = self.worn {
            s.left_in_ear = n == 2;
            s.right_in_ear = n == 2;
        }
        Some(s)
    }

    fn on_battery(&mut self, readings: &[ComponentBattery]) {
        for r in readings {
            let slot = match r.component {
                Component::Left => &mut self.left,
                Component::Right => &mut self.right,
                Component::Case => &mut self.case,
            };
            // A disconnected part reports 0 %, which is not its battery.
            *slot = r.percent.filter(|_| r.status != ChargeStatus::Disconnected).map(|percent| Battery {
                percent,
                charging: r.status == ChargeStatus::Charging,
            });
        }
    }

    /// Packets to send, in order, right after the channel opens.
    pub fn opening_packets() -> [&'static [u8]; 3] {
        [&HANDSHAKE, &ENABLE_FEATURES, &REQUEST_NOTIFICATIONS]
    }

    /// Feed one received packet. Returns the decoded message, if any, and
    /// whether it changed a setting shown in the UI.
    pub fn on_packet(&mut self, packet: &[u8]) -> (Option<Message>, bool) {
        let msg = parse(packet);
        let changed = match &msg {
            Some(Message::NoiseMode(m)) => self.noise_mode.replace(*m) != Some(*m),
            Some(Message::ConversationAwareness(on)) => self.conversation_awareness.replace(*on) != Some(*on),
            Some(Message::Battery(readings)) => {
                self.on_battery(readings);
                false
            }
            // Ignore states we do not know rather than guess and pause music.
            Some(Message::EarDetection { primary, secondary })
                if ![primary, secondary].iter().any(|e| matches!(e, EarState::Unknown(_))) =>
            {
                self.worn = Some([primary, secondary].iter().filter(|e| ***e == EarState::InEar).count() as u8);
                false
            }
            _ => false,
        };
        (msg, changed)
    }
}

/// A pretend pair of AirPods that answers like the real ones do. Used by the
/// tests and by `freakypods --demo`.
#[derive(Debug, Clone)]
pub struct SimulatedAirPods {
    handshaken: bool,
    noise_mode: NoiseMode,
    conversation_awareness: bool,
}

impl Default for SimulatedAirPods {
    fn default() -> Self {
        Self { handshaken: false, noise_mode: NoiseMode::NoiseCancellation, conversation_awareness: true }
    }
}

impl SimulatedAirPods {
    /// Handle one packet from the host; returns the packets the buds send back.
    pub fn handle(&mut self, packet: &[u8]) -> Vec<Vec<u8>> {
        if packet == HANDSHAKE {
            self.handshaken = true;
            return Vec::new();
        }
        if !self.handshaken {
            return Vec::new(); // real buds ignore everything before the handshake
        }
        if packet == REQUEST_NOTIFICATIONS {
            return vec![
                set_noise_mode(self.noise_mode).to_vec(),
                set_conversation_awareness(self.conversation_awareness).to_vec(),
            ];
        }
        match parse(packet) {
            Some(Message::NoiseMode(m)) => {
                self.noise_mode = m;
                vec![set_noise_mode(m).to_vec()]
            }
            Some(Message::ConversationAwareness(on)) => {
                self.conversation_awareness = on;
                vec![set_conversation_awareness(on).to_vec()]
            }
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_noise_mode_packets() {
        assert_eq!(set_noise_mode(NoiseMode::Off), [0x04, 0x00, 0x04, 0x00, 0x09, 0x00, 0x0D, 0x01, 0, 0, 0]);
        assert_eq!(set_noise_mode(NoiseMode::NoiseCancellation)[7], 0x02);
        assert_eq!(set_noise_mode(NoiseMode::Transparency)[7], 0x03);
        assert_eq!(set_noise_mode(NoiseMode::Adaptive)[7], 0x04);
    }

    #[test]
    fn mode_packets_round_trip() {
        for m in NoiseMode::ALL {
            assert_eq!(parse(&set_noise_mode(m)), Some(Message::NoiseMode(m)));
        }
        assert_eq!(parse(&set_conversation_awareness(true)), Some(Message::ConversationAwareness(true)));
        assert_eq!(parse(&set_conversation_awareness(false)), Some(Message::ConversationAwareness(false)));
    }

    #[test]
    fn parses_documented_battery_example() {
        let p = [
            0x04, 0x00, 0x04, 0x00, 0x04, 0x00, 0x03, //
            0x02, 0x01, 0x64, 0x02, 0x01, //
            0x04, 0x01, 0x63, 0x01, 0x01, //
            0x08, 0x01, 0x11, 0x02, 0x01,
        ];
        let Some(Message::Battery(b)) = parse(&p) else { panic!("not battery") };
        assert_eq!(
            b,
            vec![
                ComponentBattery { component: Component::Right, percent: Some(100), status: ChargeStatus::Discharging },
                ComponentBattery { component: Component::Left, percent: Some(99), status: ChargeStatus::Charging },
                ComponentBattery { component: Component::Case, percent: Some(17), status: ChargeStatus::Discharging },
            ]
        );
    }

    #[test]
    fn truncated_battery_is_rejected() {
        let p = [0x04, 0x00, 0x04, 0x00, 0x04, 0x00, 0x02, 0x02, 0x01, 0x64, 0x02, 0x01];
        assert_eq!(parse(&p), None);
    }

    #[test]
    fn parses_ear_detection_and_speech() {
        assert_eq!(
            parse(&[0x04, 0x00, 0x04, 0x00, 0x06, 0x00, 0x00, 0x02]),
            Some(Message::EarDetection { primary: EarState::InEar, secondary: EarState::InCase })
        );
        assert_eq!(
            parse(&[0x04, 0x00, 0x04, 0x00, 0x4B, 0x00, 0x02, 0x00, 0x01, 0x03]),
            Some(Message::Speech { level: 3 })
        );
    }

    #[test]
    fn rejects_non_aap_and_keeps_unknown_opcodes() {
        assert_eq!(parse(&HANDSHAKE), None);
        assert_eq!(parse(&[0x04, 0x00]), None);
        assert_eq!(
            parse(&[0x04, 0x00, 0x04, 0x00, 0x2B, 0x00, 0xAA]),
            Some(Message::Other { opcode: 0x2B, payload: vec![0xAA] })
        );
        // Unknown mode byte is not guessed at.
        assert_eq!(parse(&[0x04, 0x00, 0x04, 0x00, 0x09, 0x00, 0x0D, 0x07, 0, 0, 0]), None);
    }

    #[test]
    fn session_tracks_changes() {
        let mut s = Session::default();
        assert!(s.on_packet(&set_noise_mode(NoiseMode::Transparency)).1);
        assert!(!s.on_packet(&set_noise_mode(NoiseMode::Transparency)).1);
        assert_eq!(s.noise_mode, Some(NoiseMode::Transparency));
        assert!(s.on_packet(&set_conversation_awareness(false)).1);
        assert_eq!(s.conversation_awareness, Some(false));
    }

    fn broadcast(model: Model) -> PodsStatus {
        let ten = |percent| Some(Battery { percent, charging: false });
        PodsStatus {
            model,
            left: ten(50),
            right: ten(50),
            case: ten(80),
            left_in_ear: true,
            right_in_ear: false,
            lid_open: false,
            broadcaster_is_left: true,
            color: 0,
        }
    }

    /// As sent by real AirPods Pro 3, worn, with the case away.
    const REAL_BATTERY: [u8; 22] = [
        0x04, 0x00, 0x04, 0x00, 0x04, 0x00, 0x03, //
        0x02, 0x01, 54, 0x02, 0x01, //
        0x04, 0x01, 53, 0x02, 0x01, //
        0x08, 0x01, 0, 0x04, 0x01,
    ];

    fn ears(primary: u8, secondary: u8) -> [u8; 8] {
        [0x04, 0x00, 0x04, 0x00, 0x06, 0x00, primary, secondary]
    }

    #[test]
    fn exact_battery_replaces_the_broadcast() {
        let ad = broadcast(Model::AirPodsPro3);
        let mut s = Session::new(Some(Model::AirPodsPro3));
        assert_eq!(s.status(Some(&ad)), Some(ad.clone()), "nothing reported yet");
        assert_eq!(s.status(None), None);

        s.on_packet(&REAL_BATTERY);
        let got = s.status(Some(&ad)).unwrap();
        assert_eq!((got.left.unwrap().percent, got.right.unwrap().percent), (53, 54));
        assert_eq!(got.case, ad.case, "a disconnected case is not at 0 %");
        // Works without broadcasts, and ignores somebody else's.
        assert_eq!(s.status(None).unwrap().left.unwrap().percent, 53);
        let other = s.status(Some(&broadcast(Model::AirPodsPro2))).unwrap();
        assert_eq!((other.model, other.case), (Model::AirPodsPro3, None));
    }

    #[test]
    fn impossible_battery_is_unknown() {
        let p = [0x04, 0x00, 0x04, 0x00, 0x04, 0x00, 0x01, 0x04, 0x01, 0xFF, 0x02, 0x01];
        let Some(Message::Battery(b)) = parse(&p) else { panic!("not battery") };
        assert_eq!(b[0].percent, None);
    }

    #[test]
    fn counts_worn_buds() {
        let mut s = Session::new(Some(Model::AirPodsPro3));
        assert_eq!(s.worn(), None);
        for (packet, worn) in [(ears(0, 0), 2), (ears(1, 0), 1), (ears(0, 1), 1), (ears(0, 9), 1), (ears(2, 2), 0)] {
            s.on_packet(&packet);
            assert_eq!(s.worn(), Some(worn), "{packet:?}");
        }
        s.on_packet(&REAL_BATTERY);
        let ad = broadcast(Model::AirPodsPro3);
        assert!(!s.status(Some(&ad)).unwrap().left_in_ear, "none worn beats a late broadcast");
        s.on_packet(&ears(1, 0));
        let got = s.status(Some(&ad)).unwrap();
        assert_eq!((got.left_in_ear, got.right_in_ear), (true, false), "which one: from the broadcast");
    }

    #[test]
    fn simulator_follows_the_protocol() {
        let mut buds = SimulatedAirPods::default();
        let mut s = Session::default();
        // Ignored before the handshake, like real buds.
        assert!(buds.handle(&set_noise_mode(NoiseMode::Off)).is_empty());
        for p in Session::opening_packets() {
            for reply in buds.handle(p) {
                s.on_packet(&reply);
            }
        }
        assert_eq!(s.noise_mode, Some(NoiseMode::NoiseCancellation));
        assert_eq!(s.conversation_awareness, Some(true));
        for reply in buds.handle(&set_noise_mode(NoiseMode::Adaptive)) {
            s.on_packet(&reply);
        }
        assert_eq!(s.noise_mode, Some(NoiseMode::Adaptive));
    }
}
