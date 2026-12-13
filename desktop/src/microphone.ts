export type Microphone = { read: () => { samples: number[]; sample_rate: number }; level: () => number; close: () => void };

export async function openMicrophone(): Promise<Microphone> {
  if (!navigator.mediaDevices?.getUserMedia) throw new Error('이 환경에서는 마이크에 접근할 수 없습니다. Windows 마이크 권한을 확인하세요.');
  const stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1 } });
  let context: AudioContext | undefined;
  try {
    context = new AudioContext({ sampleRate: 16000 });
    const source = context.createMediaStreamSource(stream);
    // shortcut: ScriptProcessor keeps the embedded WebView setup small; use AudioWorklet if this API is removed.
    const processor = context.createScriptProcessor(2048, 1, 1);
    const mute = context.createGain();
    mute.gain.value = 0;
    const rate = context.sampleRate;
    const ring = new Float32Array(rate * 12);
    let written = 0;
    let dbfs = -60;
    processor.onaudioprocess = event => {
      const samples = event.inputBuffer.getChannelData(0);
      let energy = 0;
      for (const sample of samples) { ring[written++ % ring.length] = sample; energy += sample * sample; }
      dbfs = Math.max(-60, Math.min(0, 10 * Math.log10(Math.max(energy / Math.max(samples.length, 1), 1e-6))));
    };
    source.connect(processor); processor.connect(mute); mute.connect(context.destination);
    await context.resume();
    let closed = false;
    return {
      level: () => dbfs,
      read: () => {
        const count = Math.min(written, ring.length);
        return { sample_rate: rate, samples: Array.from({ length: count }, (_, i) => ring[(written - count + i) % ring.length]) };
      },
      close: () => {
        if (closed) return;
        closed = true; processor.onaudioprocess = null;
        stream.getTracks().forEach(track => track.stop());
        source.disconnect(); processor.disconnect(); mute.disconnect(); void context!.close();
      },
    };
  } catch (error) {
    stream.getTracks().forEach(track => track.stop());
    if (context) void context.close();
    throw error;
  }
}
