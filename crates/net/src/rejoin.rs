//! RustCraft's in-game reconnect extension. History uses ordinary W3GS turn and
//! leave packets, in the same order as the host originally sent them.

use crate::Packet;

const ID: u8 = 0x90;

pub type Token = [u8; 16];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Clear,
    Disconnected(u8),
    CatchingUp {
        pid: u8,
        played: u32,
        target: u32,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Message {
    Supported,
    Offer(Token),
    Request(Token),
    Begin { pid: u8, target: u32 },
    Progress { played: u32, checksum: u32 },
    Active,
    Status(Status),
}

impl Message {
    pub(crate) fn packet(self) -> Packet {
        let mut body = vec![match self {
            Self::Supported => 1,
            Self::Offer(_) => 2,
            Self::Request(_) => 3,
            Self::Begin { .. } => 4,
            Self::Progress { .. } => 5,
            Self::Active => 6,
            Self::Status(Status::Clear) => 7,
            Self::Status(Status::Disconnected(_)) => 8,
            Self::Status(Status::CatchingUp { .. }) => 9,
        }];
        match self {
            Self::Offer(token) | Self::Request(token) => body.extend(token),
            Self::Begin { pid, target } => {
                body.push(pid);
                body.extend(target.to_le_bytes());
            }
            Self::Progress { played, checksum } => {
                body.extend(played.to_le_bytes());
                body.extend(checksum.to_le_bytes());
            }
            Self::Status(Status::Disconnected(pid)) => body.push(pid),
            Self::Status(Status::CatchingUp { pid, played, target }) => {
                body.push(pid);
                body.extend(played.to_le_bytes());
                body.extend(target.to_le_bytes());
            }
            _ => {}
        }
        Packet::Other { id: ID, body }
    }

    pub(crate) fn read(packet: &Packet) -> Option<Self> {
        let Packet::Other { id: ID, body } = packet else { return None };
        let word = |bytes: &[u8]| u32::from_le_bytes(bytes.try_into().unwrap());
        Some(match body.as_slice() {
            [1] => Self::Supported,
            [2, token @ ..] => Self::Offer(token.try_into().ok()?),
            [3, token @ ..] => Self::Request(token.try_into().ok()?),
            [4, pid, a, b, c, d] => Self::Begin {
                pid: *pid,
                target: u32::from_le_bytes([*a, *b, *c, *d]),
            },
            [5, words @ ..] if words.len() == 8 => Self::Progress {
                played: word(&words[..4]),
                checksum: word(&words[4..]),
            },
            [6] => Self::Active,
            [7] => Self::Status(Status::Clear),
            [8, pid] => Self::Status(Status::Disconnected(*pid)),
            [9, pid, words @ ..] if words.len() == 8 => Self::Status(Status::CatchingUp {
                pid: *pid,
                played: word(&words[..4]),
                target: word(&words[4..]),
            }),
            _ => return None,
        })
    }
}
