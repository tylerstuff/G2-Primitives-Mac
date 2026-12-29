// The browser resamples to 24 kHz. Every 40 ms we transfer 960 signed
// little-endian samples to the local socket. The output is always silence.
class CaptionInput extends AudioWorkletProcessor {
  constructor() {
    super();
    this.buffer = new DataView(new ArrayBuffer(1920));
    this.at = 0;
    this.energy = 0;
    this.started = false;
  }
  process(inputs, outputs) {
    const output = outputs[0][0];
    output.fill(0);
    const channel = inputs[0]?.[0];
    if (!this.started && !channel) return true;
    this.started = true;
    for (let i = 0; i < output.length; i++) {
      const v = Math.max(-1, Math.min(1, channel?.[i] ?? 0));
      this.energy += v * v;
      this.buffer.setInt16(this.at * 2, Math.round(v * (v < 0 ? 32768 : 32767)), true);
      if (++this.at === 960) {
        const pcm = this.buffer.buffer;
        this.port.postMessage({ pcm, level: Math.sqrt(this.energy / 960) }, [pcm]);
        this.buffer = new DataView(new ArrayBuffer(1920));
        this.at = 0;
        this.energy = 0;
      }
    }
    return true;
  }
}
registerProcessor("caption-input", CaptionInput);
