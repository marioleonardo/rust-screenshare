// I campioni escono dal thread audio a blocchi di 20 ms: "mic1" per la voce, "mic2" in stereo.
for (const channels of [1, 2]) {
  const block = 960 * channels;
  registerProcessor(
    "mic" + channels,
    class extends AudioWorkletProcessor {
      constructor() {
        super();
        this.fresh();
        this.port.onmessage = () => (this.end = true);
      }
      fresh() {
        this.b = new Float32Array(block);
        this.n = 0;
      }
      process([c]) {
        for (let s = 0; c[0] && s < c[0].length; s++) {
          for (let k = 0; k < channels; k++) this.b[this.n++] = c[Math.min(k, c.length - 1)][s];
          if (this.n === block) {
            this.port.postMessage(this.b);
            this.fresh();
          }
        }
        return !this.end;
      }
    },
  );
}
