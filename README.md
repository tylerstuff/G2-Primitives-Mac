# G2 Primitives

Build small Even G2 interfaces on macOS with an independent Rust toolkit. The [workbench](http://127.0.0.1:7820/) starts with an empty page. The editor, Rust client and loopback HTTP API share one in-memory page and event stream. You can build and test with the glasses and ring in their cases.

## Start in the simulator

Use a current stable Rust toolchain with Cargo and the macOS command line tools. From the project directory, run the following command.

```sh
cargo run --release --locked -- sim
```

Open [127.0.0.1:7820](http://127.0.0.1:7820/). Use **Text** or **List** to add a region, then drag it in the preview. The grid is a positioning aid. It stays out of exports and lens content. **Receive input on this layer** sets the one active target. Under **Input**, choose a temple or the R1 and try a swipe. **Motion** accepts simulated axis values. **Device** stays empty until real settings arrive.

For a starting point, click the folder beside **Layers**, choose **Open JSON**, load [examples/layout.json](examples/layout.json), then **Apply layout**. Try **Swipe down** followed by **Tap**. The event log displays row 2 and the API reports index 1. A counter on this page is an independent text region. Your app decides when to change it.

- **Save JSON** stores the editable page, including layer IDs and focus. The preview persists across browser refreshes while the server runs. Restarting the server starts a new session.
- **Export current page** downloads the applied layout as [Enterprise SDK page parameters](examples/enterprise-page.json). Import the local format when reopening a project here.
- **Local API** generates shell commands for the applied page. **Capabilities** distinguishes the workbench, CLI and SDK.
- **Mirror to G2** starts Bluetooth discovery and opens a native page. Leave it off for simulator-only work. A running Rust or HTTP client can also request mirroring. Closing the browser leaves the server running. Stop mirroring or use Ctrl-C in the server terminal to release the glasses.

The workbench binds to IPv4 loopback only. It requires no API key, reads no `.env` files and makes no cloud requests. Browser policies disable microphone, camera and location access. The local API trusts processes on this Mac. Avoid exposing its port through a proxy or tunnel.

## Live translation demo

The optional [English and Korean translation demo](demos/translate/README.md) streams speech from the Mac microphone to OpenAI and displays two lines of subtitles on the G2 or in the simulator. Double-tap a temple or the R1 to open the language picker, swipe to highlight a language, then tap to select it. The demo runs as a separate Rust package and requires an OpenAI API key.

## Start a Rust offshoot

With the simulator running, use a second terminal in this directory.

```sh
cargo run --locked --example layout
cargo run --locked --example events
```

[layout.rs](examples/layout.rs) installs two labels and a focused list, then updates one label. [events.rs](examples/events.rs) watches new input and motion until Ctrl-C. It leaves the display alone. Both accept an optional simulator port after `--`.

To build in another Rust project, point the dependency at your local clone. This example assumes sibling directories.

```toml
[dependencies]
g2 = { path = "../G2-Primitives-Mac" }
anyhow = "1"
```

```rust
use g2::{Layer, Page, Rect, local::Client};

fn main() -> anyhow::Result<()> {
    let sim = Client::default();
    let mut page = Page::new();
    page.put(Layer::text(1, Rect::new(32, 32, 260, 48), "Status"))?;
    page.put(Layer::text(2, Rect::new(300, 32, 240, 48), "Idle"))?;
    sim.show(page)?;
    sim.text(2, "Ready")?;
    Ok(())
}
```

[Client](src/local.rs) uses blocking loopback requests. A second thread can wait for events while the first sends text. Use a blocking worker in an async application. A local action succeeds when the server accepts the state. A device acknowledgement arrives separately as `Update::Ack`.

For direct Bluetooth from Rust, [Bridge](src/bridge.rs) owns both arms. Start it inside a multithreaded Tokio runtime with `Bridge::start(Frame { page, pace: None }, None)`. The second argument can be a pair of left and right CoreBluetooth IDs. Set `pace` to `Some(Pace::FASTEST)` for motion. A separate macOS binary needs its own Bluetooth permission declaration, as in [Info.plist](Info.plist) and [build.rs](build.rs). Only one process should drive the glasses.

- `show(frame)` validates and queues the latest frame. Intermediate frames can be coalesced while a previous one awaits an acknowledgement.
- Drain `bridge.events` while connected. It reports `Gesture`, `Motion`, optional `Status`, `Shown(frame, layout_rebuilt, receipt)` and `Ended`. A zero-write receipt indicates a non-display change.
- `stop()` requests shutdown. Wait for `Ended` before exiting or starting a new connection. Dropping the bridge also requests shutdown.

## Page model

Use the [page types](src/page.rs) directly or send their JSON form. These are the limits enforced by this implementation.

| Primitive | Behavior |
| --- | --- |
| Canvas | 576 × 288, origin at top left. Black represents unlit pixels. Browser fonts, wrapping and list highlights approximate the lenses. |
| Layer | Unique nonzero integer ID, rectangle, body, optional border and padding. Rectangles must fit inside the canvas. Up to eight layers, including at most four lists. |
| Text | Up to 999 UTF-8 bytes, so every update can also be used to recreate the page. An empty label renders as a space. |
| List | 1–20 nonempty, single-line rows of at most 63 UTF-8 bytes each. One layer receives input, defaulting to the first. |
| Styling | Border 0–5 px, border intensity 0–15, radius 0–10 px, padding 0–32 px. Borders and padding must leave room for content. |
| Motion | One XYZ report. Request 100 through 1,000 ms in 100 ms steps, or 0 to turn off. In simulation you supply readings explicitly. |
| Input | Tap, double tap, swipe up/down, long press and release. The event includes source, target, zero-based row and press duration when available. Hardware can omit the source or selected row. |

Keep IDs and rectangles stable for frequent updates. Changing a text value sends one native update per changed label. Repeating the same page sends nothing. Moving a layer, changing styles, replacing list rows or transferring focus rebuilds the layout. A simulated swipe on the active list updates its local highlight without sending a display command. Motion never redraws the page on its own.

**Traffic.** The example page estimates 125 bytes for the initial layout and 31 bytes for its single counter change at MTU 247. The estimate includes framing and checksum. It excludes setup, heartbeats, responses and radio overhead. `last_write` holds a real receipt while mirroring. Its time ends at the firmware acknowledgement. Visible latency may differ.

## Local API

```sh
base=http://127.0.0.1:7820
curl -s "$base/api" -H 'Content-Type: application/json' -d '{"action":"text","id":1,"text":"Hello"}'
curl -s "$base/api" -H 'Content-Type: application/json' -d '{"action":"gesture","source":"ring","kind":"tap"}'
curl -s "$base/api/state"
```

| Endpoint | Result |
| --- | --- |
| `GET /api/features` | Limits, available controls and supported paths |
| `GET /api/state` | Page, focus, selection, connection state, device snapshot, change estimate, last receipt, motion and 24 recent non-motion records, newest first |
| `GET /api/state?after=N` | Updated state when revision changes or after about 1.2 seconds |
| `GET /api/events?after=N` | Ordered events including motion, plus a new revision and a missed-history flag. Each listener owns its cursor. |
| `GET /api/enterprise` | Parameters for the applied nonempty page, ready for a licensed Enterprise host |
| `POST /api` | Submit one JSON action, at most 32 KiB. Errors return HTTP 400 and leave the page intact. |

Start a listener from the current state revision. Pass each batch's revision on the next call, including after an empty timeout. History holds 256 events. On `missed: true`, read a fresh state before resuming. Clearing history or restarting the server can also invalidate a cursor. `physical` distinguishes glasses reports from local events. The event log is transient.

| Action | Extra JSON fields |
| --- | --- |
| `page` | `page` containing `layers` and optional `focus`. See [layout.json](examples/layout.json). |
| `put` | One `layer` and optional `focus: true` |
| `text` | `text` and optional `id`, default 1. A missing layer starts at x 32, y 88, width 512 and height 200. |
| `focus`, `remove` | Layer `id` |
| `gesture` | `source` of `left`, `right` or `ring`, and `kind` of `tap`, `double_tap`, `swipe_up`, `swipe_down`, `long_press` or `release` |
| `sample` | Numeric `x`, `y` and `z`. Injection is disabled while connected. |
| `motion` | `interval_ms`. Applies to the device when mirrored. |
| `mirror` | Boolean `enabled`. Enabling starts Bluetooth and can replace the current lens view. |
| `clear` | No fields. Clears the page while retaining the current session. |
| `clear_events` | No fields. Clears the event history while preserving the page. |

## Hardware and SDK capabilities

The [display guide](https://hub.evenrealities.com/docs/build/display) describes 16 green levels, positioned text, lists and image containers. Native text uses the firmware font. The SDK can set stacking order, text intensity on supported versions and contextual menus. The direct Rust editor currently covers text, lists and border styling.

| Access path | What it offers |
| --- | --- |
| Direct Mac Bluetooth | Native text and patches, G2 and paired R1 input, XYZ motion, read-only settings, image transfer and a separate navigation command. This is an independent implementation. |
| [Even Hub device APIs](https://hub.evenrealities.com/docs/build/device-apis) | Temple and ring gestures, IMU, live device state including wear, battery, charging and case, and 16 kHz mono PCM from the four glasses microphones. With permission, location, phone microphone, photos and camera access come from the phone. G2 has no onboard camera or speaker. |
| [Widgets](https://hub.evenrealities.com/docs/build/widgets) and [notifications](https://hub.evenrealities.com/docs/build/notifications) | A dashboard card, an expanded view and opt-in notifications through the Even app. A widget is a glanceable view. Interactive behavior belongs in the plugin. |
| [Enterprise SDK](https://github.com/even-realities/enterprise_sdk) | Licensed native Android and iOS hosts, plus a Flutter adapter. Features include page control, custom menus, processed microphone audio, motion and firmware management. Enterprise requires compatible firmware and a signed license for the exact glasses serial number. The SDK targets G2. Direct R1 pairing is separate. |

For a mobile offshoot, use [Enterprise page commands](https://hub.evenrealities.com/docs/enterprise/evenhub) with `Page::enterprise_parameters()` for `createPage` or `rebuildPage`, then `Layer::enterprise_text()` for `updateText`. The exporter uses stable container names, one input target and explicit stacking order. It provides host parameters only. The mobile SDK handles licensing, transport and page sessions.

### Microphones and speaker labels

The G2 has four microphones. The documented app output is a single 16 kHz mono stream. There is no documented interface for four independent raw microphone channels. The Mac workbench keeps capture disabled.

| Goal | Available path |
| --- | --- |
| Read microphone audio directly on a Mac | [Direct Bluetooth capture](https://github.com/Wang-Yu-Che/even-g2-go) has been demonstrated independently of the Enterprise SDK. A Rust client would need to subscribe to STREAM and enable audio for an active page. Live capture is outside the current build. |
| Get Even's wearer or bystander estimate | Standard [Even Hub SDK 0.0.14 and later](https://hub.evenrealities.com/docs/reference/changelog#phone-and-sensor-access) exposes `speakerRole` to plugins running in the Even phone app. Enterprise enrollment is optional for this route. |
| Use a native iOS or Android app | The [Enterprise SDK](https://github.com/even-realities/enterprise_sdk/blob/main/docs/enterprise/enterprise-android-sdk.md#glasses-microphone-lc3-and-pcm) handles decoding, audio processing and speaker-role smoothing on compatible licensed devices. |
| Keep processing entirely on a Mac | Rust can decode LC3 locally. The client would need a separate model or algorithm to estimate who is speaking. |

The [standard SDK](https://www.npmjs.com/package/%40evenrealities/even_hub_sdk) describes `direction` as a signed tag for a frame, with no specified physical units. It may be missing. The host estimates `self`, `other` or `unknown`. Several bystanders can all be classified as `other`. The app cannot identify a particular person from this label.

**Check hardware later.** `g2 check` reports `stream_notify.left` and `stream_notify.right` for the discovered STREAM service and characteristic (`6450/6402`). It opens the control connections and inspects the GATT table without subscribing to audio or enabling the microphones. A matching endpoint does not guarantee successful capture, tagged data or speaker labels.

**Test the codec offline.** [audio_format.rs](examples/audio_format.rs) exercises the [Rust LC3 codec](https://docs.rs/lc3/0.2.0/lc3/) using a synthetic signal. It models one reported packet format with five 40-byte frames and a five-byte trailer. The example leaves the trailer uninterpreted. The test never opens Bluetooth or a microphone, plays sound or saves audio.

```sh
cargo run --locked --release --example audio_format
```

### Hardware observations on one stock pair

Earlier macOS sessions with one stock pair exercised both arms at MTU 247, native positioning, text patches, four image tiles, page shutdown and R1 taps through the glasses. A direct R1 subscription succeeded. Direct ring gestures still need confirmation. Simulator tests cover the Rust client, layout export and event flow. Native multi-layer list selection, border styling, long press/release, the extended settings parser and STREAM discovery still need hardware confirmation. The settings reader uses protocol fixtures and leaves missing optional fields unknown. Zero-valued optical presets use the protocol defaults. Wear detection is a preference, separate from live wear state.

| Earlier device test | Result |
| --- | --- |
| Native text sweep | 180 changes acknowledged in 18 seconds. Median sampled acknowledgement was 51 ms. |
| Three-axis motion | 318 reports over a 32-second run at P100, about 9.93 Hz. The vector behaved like acceleration including gravity. |
| Navigation bearing | Nine reports in 10.5 seconds with a shortest observed gap of 990 ms. A custom page ended the navigation feed. No independent turn-rate stream was established. |
| Full-screen image | Four 288 × 144 grayscale tiles plus an initial transfer. The visible bitmap data alone totaled 83,416 bytes and took seconds to send. |

Use motion for tilt or movement. For a genuine north-relative heading on this firmware, the navigation command occupies the stock screen. A 10 Hz text update rate tells us how quickly the display accepts changes, independently of the compass sample rate.

### Optional direct commands

Leave mirroring off while using another Bluetooth command. Open both arms. If the phone holds the connection, temporarily turn off Bluetooth on the phone for the direct Mac session. The ring is optional. No forgetting or rebinding is part of the client.

```sh
cargo build --release --locked
./target/release/g2 scan
./target/release/g2 check
./target/release/g2 status
./target/release/g2 height
./target/release/g2 text --x 32 --y 90 "First" "Second" --seconds 30
./target/release/g2 input --seconds 20
./target/release/g2 imu --pace 100 --seconds 15
./target/release/g2 imu-bench --paces 100,200,500 --seconds 9
./target/release/g2 image /path/to/image.png
./target/release/g2 compass --seconds 30
./target/release/g2 ring --seconds 20
```

The default CLI scan is 10 seconds. Use `--scan-seconds 20` for a longer scan. The workbench scans for seven seconds on a mirror request. For multiple pairs supply both `--left ID --right ID` from a scan. The ring command accepts `--id ID`. The G2 session handshake synchronizes device time with the Mac. `status` and `height` do not open a page or change optical preferences. The optional `G2_DEBUG` and `G2_TRACE` diagnostics can show identifiers and raw sensor data.

## Verify and extend

```sh
cargo fmt --all -- --check
cargo test --locked --all-targets
cargo test --locked --doc
cargo clippy --locked --all-targets -- -D warnings
```

The [integration test](tests/workbench.rs) starts an isolated loopback server. No device connection, audio capture or external API is involved. For new features, begin with [Page](src/page.rs), [local client](src/local.rs), [simulator](src/simulator.rs), [device events](src/bridge.rs) or [native updates](src/display.rs).

### Protocol references

The Rust implementation uses general-purpose libraries. These references helped identify message fields and device behavior.

- [Even Hub field map](https://github.com/Commute773/g2-r1-re-tools-and-guide/blob/main/proto/g2/EvenHub.proto) and [settings field map](https://github.com/Commute773/g2-r1-re-tools-and-guide/blob/main/proto/g2/g2_setting.proto)
- [Even navigation guide](https://support.evenrealities.com/hc/en-us/articles/14273871101071-Navigate) and [navigation fields](https://github.com/Commute773/g2-r1-re-tools-and-guide/blob/main/proto/g2/navigation.proto)
- [even-g2-go](https://github.com/Wang-Yu-Che/even-g2-go), [OpenEvenSdk protocol notes](https://github.com/Thepizzapie/OpenEvenSdk/blob/main/PROTOCOL.md) and [G2 advertisement notes](https://github.com/jimrandomh/faceclaw/blob/main/app/g2/even-advertisement.ts)
- [Even R1 pairing](https://support.evenrealities.com/hc/en-us/articles/13772377058575-How-to-Pair), [R1 input notes](https://github.com/KennethAshley/even-g2-ring) and [MentraOS R1 controller](https://github.com/Mentra-Community/MentraOS/blob/dev/mobile/modules/bluetooth-sdk/android/src/main/java/com/mentra/bluetoothsdk/controllers/R1.kt)
