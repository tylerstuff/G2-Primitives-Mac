# Live translation for G2

This Rust demo streams speech from the Mac microphone to [GPT-Realtime-Translate](https://developers.openai.com/api/docs/guides/realtime-translation). The workbench sends two rolling lines of native text to the G2. The Mac preview shows the same captions. There is no voice playback.

## Run on macOS

Clone the [full repository](../../README.md) so the demo can use its parent Rust crate. Set `OPENAI_API_KEY` in the environment or in a Git-ignored `.env.local` file at the repository root. Live translation and **Try sample** both use the paid OpenAI API.

Start [G2 Primitives](http://127.0.0.1:7820/) from the repository root if it is not already running.

```sh
cargo run --locked --release -- sim
```

In another terminal, from the same directory, start the translator.

```sh
cargo run --locked --release --manifest-path demos/translate/Cargo.toml
```

Open [Live translation](http://127.0.0.1:7823/). If you see **Connect G2**, select it to mirror through the existing workbench. For Mac-only use, leave mirroring off. No ring is required.

1. Select **English** or **Korean** as the output in the upper right. Input language detection is automatic.
2. Press **Start translating** and allow the browser to use the Mac microphone. Start speaking when **Listening** appears. The meter responds to the incoming signal.
3. To switch without looking at the Mac, double-tap a G2 temple or the R1. Swipe either way to move the arrow, then tap to select. Double-tap again to cancel. The menu closes after 12 seconds of inactivity.
4. Press **Stop** or Escape to release the microphone. Final words may still arrive while the service finishes. The last two lines remain visible. **Restore display** returns to the previous workbench layout while the demo owns the page.

The language choice works during a session. A change updates the existing OpenAI stream and starts a fresh caption window. The menu holds the lenses while browsing. Canceling returns to the latest caption. If another client changes the workbench layout, the translator yields the display.

For a silent live API test, use **Try sample** from the initial screen. The build uses the local macOS voices Yuna and Samantha to synthesize Korean and English fixtures. The demo sends the opposite-language fixture to OpenAI. This exercises the same browser audio processor without opening a microphone. The sample is available when its system voice is installed. After a run, restore the display to show the sample button again.

### Audio and privacy

- Make sure everyone nearby agrees before starting. Audio goes to OpenAI over the dedicated realtime translation endpoint while the stream runs. Incoming silence is streamed too. Each run has a ten-minute limit. Close the tab or press Stop when done.
- The Rust service reads an existing `OPENAI_API_KEY` from the demo's local environment file, the main project's `.env.local`, or the process environment. The API key stays on the Mac server. Both local services listen on loopback.
- The demo processes mono PCM16 at 24 kHz in 40 ms chunks. It ignores returned speech audio. It writes no microphone recordings or caption logs. The browser and workbench retain the current view in memory. The workbench's display preview is visible to other local clients.
- [OpenAI's translation guide](https://developers.openai.com/cookbook/examples/voice_solutions/realtime_translation_guide) notes that speech already in the selected output language may produce no subtitles. To check English speech, select Korean. For Korean speech, select English.
- If connection fails, wake both arms and temporarily turn off Bluetooth on the phone. After **Reconnect G2**, wait for **G2 connected**. A Mac-only session can continue during reconnection.

## Development

The demo is a separate Cargo package. The main workbench has no OpenAI dependency or audio capture path. `TRANSLATE_PORT` changes the local demo port. `G2_PORT` selects the workbench. The default ports are 7823 and 7820.

```sh
cargo test --locked --manifest-path demos/translate/Cargo.toml
cargo clippy --locked --manifest-path demos/translate/Cargo.toml --all-targets -- -D warnings
```

The tests cover caption wrapping, the two-language picker, timeout and cancellation, restoration, origin checks and error redaction. They require no API call or microphone.
