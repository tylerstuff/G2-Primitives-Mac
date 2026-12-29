//! G2 session setup and native page commands. See README for wire references.
use crate::{
    fields::{Fields, Message},
    picture::{Picture, Tile},
    rate::Pace,
    wire::{self, HUB},
};
use anyhow::{Result, ensure};
use chrono::Local;

fn header(command: u32, id: u32) -> Message {
    Message::default().number(1, command).number(2, id)
}

pub fn handshake(mtu: u16) -> Result<Vec<Vec<u8>>> {
    let now = Local::now();
    session_packets(
        mtu,
        now.timestamp() as u64,
        now.offset().local_minus_utc() / 900,
    )
}

fn session_packets(mtu: u16, seconds: u64, quarters: i32) -> Result<Vec<Vec<u8>>> {
    let mut packets = Vec::new();
    let mut add = |flag, message: Message| -> Result<()> {
        let next = packets.len() as u8 + 1;
        packets.extend(wire::frames(next, [0x80, flag], message.0, mtu)?);
        Ok(())
    };
    let hello = |id| header(4, id).nested(3, Message::default().number(1, 1).number(2, 4));
    let mode = |id, value| header(5, id).nested(4, Message::default().number(1, value));
    let clock = |id| {
        header(128, id).nested(
            128,
            Message::default()
                .explicit(1, seconds)
                .explicit(2, quarters as u64),
        )
    };
    add(0, hello(12))?;
    add(0x20, mode(14, 2))?;
    add(0x20, clock(15))?;
    add(0, hello(16))?;
    add(0, hello(17))?;
    add(0x20, mode(18, 1))?;
    add(0x20, clock(19))?;
    Ok(packets)
}

pub fn launch(mtu: u16) -> Result<Vec<Vec<u8>>> {
    let origin = Message::default().explicit(1, 0).explicit(2, 0);
    let destination = Message::default().nested(2, Message::default().nested(2, origin));
    let request = header(2, 156).nested(4, Message::default().nested(3, destination));
    wire::frames(0x92, [1, 0x20], request.0, mtu)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
pub struct Position {
    pub x: u32,
    pub y: u32,
}

impl Position {
    pub fn new(x: u32, y: u32) -> Result<Self> {
        ensure!(
            x < 576 && y < 288,
            "Position is outside the 576 × 288 display"
        );
        Ok(Self { x, y })
    }
}

impl Default for Position {
    fn default() -> Self {
        Self { x: 24, y: 24 }
    }
}

fn area(name: &str, pos: Position) -> Message {
    Message::default()
        .number(1, pos.x)
        .number(2, pos.y)
        .number(3, 576 - pos.x)
        .number(4, 288 - pos.y)
        .number(9, 1)
        .bytes(10, name.as_bytes())
}

const START: u32 = 201;

/// A command and the response it should produce. Result codes for a page
/// rebuild and an in-place text update differ from their reply command IDs.
pub struct Request {
    payload: Message,
    ack: Expected,
}

pub struct Expected {
    pub id: u32,
    command: u64,
    result: u64,
}

impl Request {
    fn new(id: u32, command: u32, tag: u32, body: Message, success: u64) -> Self {
        let response = if command == 12 { 12 } else { command + 1 };
        Self {
            payload: header(command, id).nested(tag, body),
            ack: Expected {
                id,
                command: response.into(),
                result: success,
            },
        }
    }

    pub fn encode(self, seq: u8, mtu: u16) -> Result<(Expected, Vec<Vec<u8>>)> {
        Ok((self.ack, wire::frames(seq, HUB, self.payload.0, mtu)?))
    }
}

impl Expected {
    pub fn accepts(&self, reply: Reply) -> Result<bool> {
        let Reply::Ack {
            id,
            command,
            result,
        } = reply
        else {
            return Ok(false);
        };
        if id != u64::from(self.id) || command != self.command {
            return Ok(false);
        }
        // A successful CREATE carries an empty result message (proto3 default).
        ensure!(
            result.unwrap_or(0) == self.result,
            "G2 rejected message {id} (response {command}, result {result:?})"
        );
        Ok(true)
    }
}

pub fn start_text() -> Request {
    let row = Message::default()
        .number(1, 1)
        .number(2, 576)
        .number(3, 1)
        .bytes(4, "…".as_bytes());
    let focus = area("hud", Position { x: 0, y: 0 })
        .nested(11, row)
        .number(12, 1);
    let page = Message::default()
        .number(1, 1)
        .nested(2, focus)
        .number(5, 10000);
    Request::new(START, 0, 3, page, 0)
}

pub fn show(id: u32, text: &str, pos: Position) -> Request {
    let label = area("page", pos).number(11, 1).bytes(12, text.as_bytes());
    Request::new(
        id,
        7,
        7,
        Message::default().number(1, 1).nested(3, label),
        6,
    )
}

/// Rebuild the set of text/list regions in a single command. A blank
/// native text region keeps input capture alive while the page is clear.
pub fn layout(id: u32, page: &crate::Page) -> Result<Request> {
    use crate::Body;
    page.validate()?;
    if page.layers.is_empty() {
        return Ok(show(id, " ", Position::default()));
    }
    let mut content = Message::default().number(1, page.layers.len() as u32);
    for layer in &page.layers {
        let r = layer.rect;
        let area = Message::default()
            .number(1, r.x)
            .number(2, r.y)
            .number(3, r.width)
            .number(4, r.height)
            .number(5, layer.border.into())
            .number(
                6,
                if layer.border > 0 {
                    layer.border_color.into()
                } else {
                    0
                },
            )
            .number(7, layer.border_radius.into())
            .number(8, layer.padding.into())
            .number(9, layer.id)
            .bytes(10, layer.name().as_bytes());
        let capture = u32::from(page.focused() == Some(layer.id));
        match &layer.body {
            Body::Text { text } => {
                let text = if text.is_empty() { " " } else { text };
                content = content.nested(3, area.number(11, capture).bytes(12, text.as_bytes()));
            }
            Body::List { items } => {
                let mut rows = Message::default()
                    .number(1, items.len() as u32)
                    .number(2, layer.item_width())
                    .number(3, 1);
                for item in items {
                    rows = rows.bytes(4, item.as_bytes());
                }
                content = content.nested(2, area.nested(11, rows).number(12, capture));
            }
        }
    }
    Ok(Request::new(id, 7, 7, content, 6))
}

pub fn heartbeat(id: u32) -> Request {
    Request::new(id, 12, 14, Message::default(), 12)
}

pub fn close(id: u32) -> Request {
    Request::new(id, 9, 11, Message::default(), 10)
}

pub fn replace(id: u32, text: &str) -> Request {
    patch(id, 1, "page", text)
}
pub fn patch(id: u32, layer: u32, name: &str, text: &str) -> Request {
    let text = if text.is_empty() { " " } else { text };
    let update = Message::default()
        .number(1, layer)
        .bytes(2, name.as_bytes())
        .number(4, text.len() as u32)
        .bytes(5, text.as_bytes());
    Request::new(id, 5, 9, update, 8)
}

pub fn start_image(picture: &Picture) -> Request {
    let mut page = Message::default().number(1, picture.tiles.len() as u32);
    for tile in &picture.tiles {
        let area = Message::default()
            .number(1, tile.x)
            .number(2, tile.y)
            .number(3, 288)
            .number(4, 144)
            .number(5, tile.id)
            .bytes(6, tile.name.as_bytes());
        page = page.nested(4, area);
    }
    Request::new(START, 0, 3, page.number(5, 10000), 0)
}

pub const IMAGE_BLOCK: usize = 3800;

pub fn fragment(id: u32, tile: &Tile, session: u32, index: usize, data: &[u8]) -> Request {
    let piece = Message::default()
        .number(1, tile.id)
        .bytes(2, tile.name.as_bytes())
        .number(3, session)
        .number(4, tile.bmp.len() as u32)
        .number(6, index as u32)
        .number(7, data.len() as u32)
        .bytes(8, data);
    Request::new(id, 3, 5, piece, 4)
}

#[derive(Default, Debug, Eq, PartialEq, Copy, Clone, serde::Serialize)]
pub struct Gesture {
    pub kind: u64,
    pub source: u64,
    pub target: Option<u32>,
    pub index: Option<u32>,
}

impl Gesture {
    pub fn name(self) -> &'static str {
        match self.kind {
            0 => "Tap",
            1 => "Swipe up",
            2 => "Swipe down",
            3 => "Double tap",
            9 => "Long press",
            10 => "Release",
            _ => "Unknown",
        }
    }

    pub fn origin(self) -> &'static str {
        match self.source {
            1 => "Right temple",
            2 => "R1 ring",
            3 => "Left temple",
            _ => "G2",
        }
    }
}

#[derive(serde::Deserialize, Debug, PartialEq, Copy, Clone, serde::Serialize)]
pub struct Sample {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Sample {
    pub fn label(self) -> String {
        format!(
            "MOTION   /   G2\n\nX   {:+.3}\nY   {:+.3}\nZ   {:+.3}",
            self.x, self.y, self.z
        )
    }
}

pub fn imu(id: u32, pace: Option<Pace>) -> Request {
    // Even G2 command 19 uses request branch 22 and returns command 20, branch 23.
    // Sending the control under tag 20 can enable the IMU but ignores its pace.
    let enabled = u64::from(pace.is_some());
    let control = Message::default()
        .explicit(1, enabled)
        .number(2, pace.unwrap_or(Pace::FASTEST).code());
    Request::new(id, 19, 22, control, enabled)
}

#[derive(Debug, PartialEq)]
pub enum Reply {
    Motion(Sample),
    Ack {
        id: u64,
        command: u64,
        result: Option<u64>,
    },
    Gesture(Gesture),
    Exit,
    Other,
}

pub fn parse(payload: &[u8]) -> Result<Reply> {
    let fields = Fields::parse(payload)?;
    let Some(command) = fields.number(1) else {
        return Ok(Reply::Other);
    };
    if command == 2 {
        if let Some(event) = fields.child(13)? {
            // The type field depends on whether the target is a list, text, or system.
            // A tap is the protocol default, so its field can be absent.
            for (tag, kind_field) in [(1, 5), (2, 3), (3, 1)] {
                if let Some(value) = event.child(tag)? {
                    let kind = value.number(kind_field).unwrap_or(0);
                    let source = if tag == 3 {
                        value.number(2).unwrap_or(0)
                    } else {
                        0
                    };
                    return Ok(match kind {
                        0..=3 | 9..=10 => Reply::Gesture(Gesture {
                            kind,
                            source,
                            target: if tag == 3 {
                                None
                            } else {
                                value.number(1).and_then(|v| v.try_into().ok())
                            },
                            index: if tag == 1 {
                                u32::try_from(value.number(4).unwrap_or_default()).ok()
                            } else {
                                None
                            },
                        }),
                        6..=7 if tag == 3 => Reply::Exit,
                        8 if tag == 3 => {
                            let Some(report) = value.child(3)? else {
                                return Ok(Reply::Other);
                            };
                            let values = [1, 2, 3].map(|tag| report.float(tag));
                            if values.iter().all(Option::is_none) {
                                return Ok(Reply::Other);
                            }
                            let [x, y, z] = values.map(Option::unwrap_or_default);
                            ensure!(
                                [x, y, z].into_iter().all(f32::is_finite),
                                "Invalid motion data"
                            );
                            Reply::Motion(Sample { x, y, z })
                        }
                        _ => Reply::Other,
                    });
                }
            }
        }
        return Ok(Reply::Other);
    }
    let Some(id) = fields.number(2) else {
        return Ok(Reply::Other);
    };
    let tag = match command {
        1 => 4,
        4 => 6,
        6 => 10,
        8 => 8,
        10 => 12,
        12 => 15,
        20 => 23,
        _ => return Ok(Reply::Other),
    };
    let Some(body) = fields.child(tag)? else {
        return Ok(Reply::Other);
    };
    let result = if command == 12 {
        body.number(2)
    } else {
        body.number(8).or(body.number(1))
    };
    Ok(Reply::Ack {
        id,
        command,
        result,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_patch_updates_one_native_region() {
        use crate::fields::Field;
        use crate::{Layer, Page, Rect};
        let mut page = Page::new();
        page.put(Layer::text(7, Rect::new(0, 0, 220, 60), "Time"))
            .unwrap();
        page.put(Layer::list(
            42,
            Rect::new(0, 80, 520, 160),
            vec!["One".into(), "Two".into()],
        ))
        .unwrap();
        page.focus = Some(42);
        let layout = layout(14, &page).unwrap();
        let content = Fields::parse(&layout.payload.0)
            .unwrap()
            .child(7)
            .unwrap()
            .unwrap();
        assert_eq!(content.number(1), Some(2));
        let list = content.child(2).unwrap().unwrap();
        assert_eq!(list.number(9), Some(42));
        assert_eq!(list.number(12), Some(1));
        assert_eq!(list.child(11).unwrap().unwrap().number(1), Some(2));
        assert!(content.child(3).unwrap().unwrap().number(11).is_none());
        let patch = patch(15, 7, "g7", "12:45");
        let update = Fields::parse(&patch.payload.0)
            .unwrap()
            .child(9)
            .unwrap()
            .unwrap();
        assert_eq!(update.number(1), Some(7));
        assert_eq!(update.text(2), Some("g7"));
        assert_eq!(update.text(5), Some("12:45"));
        assert!(
            !update
                .0
                .iter()
                .any(|f| matches!(f, Field::Bytes(_, b"Time")))
        );
    }

    #[test]
    fn selection_and_long_press_events() {
        let list = Message::default().number(1, 42).number(4, 2);
        let input = Message::default()
            .number(1, 2)
            .nested(13, Message::default().nested(1, list));
        assert_eq!(
            parse(&input.0).unwrap(),
            Reply::Gesture(Gesture {
                target: Some(42),
                index: Some(2),
                ..Default::default()
            })
        );
        for kind in [9, 10] {
            assert_eq!(
                parse(&[8, 2, 106, 6, 26, 4, 8, kind, 16, 2]).unwrap(),
                Reply::Gesture(Gesture {
                    kind: kind.into(),
                    source: 2,
                    ..Default::default()
                })
            );
        }
    }

    #[test]
    fn matches_recorded_glasses_replies_to_their_commands() {
        // Captured G2 notification bodies, excluding the transport frame and CRC.
        for (request, bytes) in [
            (start_text(), &[8, 1, 16, 201, 1, 34, 0][..]),
            (
                show(1, "test", Position::default()),
                &[8, 8, 16, 1, 66, 2, 8, 6],
            ),
            (replace(7, "next"), &[8, 6, 16, 7, 82, 2, 8, 8]),
            (heartbeat(2), &[8, 12, 16, 2, 122, 2, 16, 12]),
            (close(54), &[8, 10, 16, 54, 98, 2, 8, 10]),
        ] {
            assert!(request.ack.accepts(parse(bytes).unwrap()).unwrap());
        }
    }

    #[test]
    fn moves_native_text_and_keeps_it_within_lens_bounds() {
        let request = show(1, "Hello", Position::new(200, 94).unwrap());
        let page = Fields::parse(&request.payload.0)
            .unwrap()
            .child(7)
            .unwrap()
            .unwrap();
        let text = page.child(3).unwrap().unwrap();
        assert_eq!(
            [1, 2, 3, 4].map(|tag| text.number(tag).unwrap()),
            [200, 94, 376, 194]
        );
        assert!(Position::new(576, 0).is_err());
        assert!(Position::new(0, 288).is_err());
    }

    #[test]
    fn imu_uses_the_device_pace_branch_and_checks_the_acknowledged_state() {
        // A wrong request branch still opened the stream at the 1 Hz fallback.
        // Check the actual outgoing bytes as well as the acknowledgement.
        let start = imu(2, Some(Pace::FASTEST));
        assert_eq!(start.payload.0, [8, 19, 16, 2, 0xb2, 1, 4, 8, 1, 16, 100]);
        assert!(
            start
                .ack
                .accepts(parse(&[8, 20, 16, 2, 0xba, 1, 2, 8, 1]).unwrap())
                .unwrap()
        );
        assert!(
            start
                .ack
                .accepts(parse(&[8, 20, 16, 2, 0xba, 1, 0]).unwrap())
                .is_err()
        );
        let stop = imu(3, None);
        assert!(
            stop.ack
                .accepts(parse(&[8, 20, 16, 3, 0xba, 1, 0]).unwrap())
                .unwrap()
        );
        assert!(!stop.ack.accepts(parse(&[8, 20, 16, 3]).unwrap()).unwrap());
        assert!(
            stop.ack
                .accepts(parse(&[8, 20, 16, 3, 0xba, 1, 2, 8, 1]).unwrap())
                .is_err()
        );
        for pace in Pace::all() {
            let request = imu(1, Some(pace));
            let body = Fields::parse(&request.payload.0)
                .unwrap()
                .child(22)
                .unwrap()
                .unwrap();
            assert_eq!(body.number(2), Some(pace.code().into()));
        }
    }

    #[test]
    fn recorded_g2_imu_sample() {
        let body = [
            8, 2, 0x6a, 21, 0x1a, 19, 8, 8, 0x1a, 15, 0x0d, 0x5a, 0x6f, 0x40, 0xbe, 0x15, 0x7a,
            0x99, 0xdd, 0xbd, 0x1d, 0xc8, 0x1f, 0x7b, 0x3f,
        ];
        let Reply::Motion(s) = parse(&body).unwrap() else {
            panic!("Missing motion report")
        };
        assert!((s.x + 0.1879).abs() < 0.0001);
        assert!((s.y + 0.1082).abs() < 0.0001);
        assert!((s.z - 0.981).abs() < 0.0001);
        assert!(parse(&body[..24]).is_err());
    }

    #[test]
    fn reads_image_status_after_container_id() {
        let body = [
            8, 4, 16, 1, 50, 17, 8, 10, 18, 2, 116, 48, 24, 1, 32, 246, 162, 1, 56, 216, 29, 64, 4,
        ];
        assert_eq!(
            parse(&body).unwrap(),
            Reply::Ack {
                id: 1,
                command: 4,
                result: Some(4)
            }
        );
    }

    #[test]
    fn distinguishes_stale_replies_from_rejections() {
        let expected = show(1, "test", Position::default()).ack;
        assert!(
            !expected
                .accepts(parse(&[8, 8, 16, 2, 66, 2, 8, 6]).unwrap())
                .unwrap()
        );
        assert!(
            !expected
                .accepts(parse(&[8, 6, 16, 1, 82, 2, 8, 8]).unwrap())
                .unwrap()
        );
        assert!(
            expected
                .accepts(parse(&[8, 8, 16, 1, 66, 2, 8, 7]).unwrap())
                .is_err()
        );
        assert!(
            expected
                .accepts(parse(&[8, 8, 16, 1, 66, 0]).unwrap())
                .is_err()
        );
        assert!(parse(&[8, 8, 16, 1, 66, 2, 8]).is_err());
    }

    #[test]
    fn decodes_recorded_ring_taps_and_text_swipe() {
        let tap = [8, 2, 106, 4, 26, 2, 16, 2];
        let double = [8, 2, 106, 6, 26, 4, 8, 3, 16, 2];
        let swipe = [8, 2, 106, 12, 18, 10, 8, 1, 18, 4, 112, 97, 103, 101, 24, 2];
        for (bytes, kind, source) in [(&tap[..], 0, 2), (&double[..], 3, 2), (&swipe[..], 2, 0)] {
            assert_eq!(
                parse(bytes).unwrap(),
                Reply::Gesture(Gesture {
                    kind,
                    source,
                    target: if kind == 2 { Some(1) } else { None },
                    index: None
                })
            );
        }
        for exit in 6..=7 {
            assert_eq!(parse(&[8, 2, 106, 4, 26, 2, 8, exit]).unwrap(), Reply::Exit);
        }
    }

    #[test]
    fn image_fragments_carry_tile_session_size_and_block_position() {
        let tile = Tile {
            id: 12,
            name: "t2".into(),
            x: 0,
            y: 144,
            bmp: vec![0xbb; 20_854],
        };
        let chunk = &tile.bmp[5 * IMAGE_BLOCK..];
        let request = fragment(23, &tile, 4, 5, chunk);
        let message = Fields::parse(&request.payload.0).unwrap();
        assert_eq!((message.number(1), message.number(2)), (Some(3), Some(23)));
        let data = message.child(5).unwrap().unwrap();
        for (tag, expected) in [(1, 12), (3, 4), (4, 20_854), (6, 5), (7, 1854)] {
            assert_eq!(data.number(tag), Some(expected));
        }
        // Synthetic updateImage success. The other tests use recorded replies.
        assert!(
            request
                .ack
                .accepts(parse(&[8, 4, 16, 23, 50, 2, 8, 4]).unwrap())
                .unwrap()
        );
    }
}
