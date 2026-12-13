from dataclasses import dataclass
import csv
import math
import os
from pathlib import Path


LAUGHTER_CLASSES = (
    "Laughter", "Baby laughter", "Giggle", "Snicker", "Belly laugh", "Chuckle, chortle",
)


def load_yamnet():
    native = Path(__file__).parent / "native" / "yamnet"
    engine = os.environ.get("AUTORECORD_INFERENCE", "native" if (native / "bin" / "autorecord-yamnet.exe").is_file() else "tensorflow")
    if engine == "native":
        from native_detector import NativeYamnet
        class_map = native / "models" / "yamnet_class_map.csv"
    elif engine == "tensorflow":
        os.environ.setdefault("TF_CPP_MIN_LOG_LEVEL", "2")
        os.environ.setdefault("TFHUB_CACHE_DIR", str(Path(__file__).parent / ".model-cache"))
        import tensorflow_hub as hub
        model = hub.load("https://tfhub.dev/google/yamnet/1")
        class_map = model.class_map_path().numpy().decode()
    else:
        raise ValueError("AUTORECORD_INFERENCE must be native or tensorflow")
    with open(class_map, encoding="utf-8") as source:
        names = {int(row["index"]): row["display_name"] for row in csv.DictReader(source)}
    indices = [index for index, name in names.items() if name in LAUGHTER_CLASSES]
    if len(indices) != len(LAUGHTER_CLASSES):
        raise RuntimeError("YAMNet laughter classes missing or ambiguous")
    if engine == "native":
        model = NativeYamnet(native)
    return model, names, indices


def laughter_score(scores, indices):
    # Short reactions can disappear when averaged with quieter frames.
    return float(scores[:, indices].max())


@dataclass
class Gate:
    threshold: float = 0.45
    hits_required: int = 2
    cooldown: float = 10.0
    hits: int = 0
    last_mark: float = -math.inf

    def update(self, score, seconds):
        if not math.isfinite(score) or not math.isfinite(seconds) or seconds < 0:
            self.hits = 0
            return False
        self.hits = self.hits + 1 if score >= self.threshold else 0
        if self.hits >= self.hits_required and seconds - self.last_mark >= self.cooldown:
            self.last_mark = seconds
            self.hits = 0
            return True
        return False


def timecode(seconds):
    milliseconds = max(0, round(seconds * 1000))
    seconds, ms = divmod(milliseconds, 1000)
    minutes, sec = divmod(seconds, 60)
    hours, minute = divmod(minutes, 60)
    return f"{hours:02}:{minute:02}:{sec:02}.{ms:03}"


def volume_meter(rms, peak):
    db = 20 * math.log10(max(rms, 1e-6))
    peak_db = 20 * math.log10(max(peak, 1e-6))
    filled = round(min(1, max(0, (db + 60) / 60)) * 20)
    bar = "#" * filled + "-" * (20 - filled)
    warning = " NEAR CLIP" if peak >= 0.99 else ""
    return f"volume=[{bar}] {db:6.1f} dBFS peak={peak_db:5.1f}{warning}"
