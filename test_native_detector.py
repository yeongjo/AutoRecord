import json
from pathlib import Path
import struct
import subprocess
import sys
import unittest

ROOT = Path(__file__).parent
NATIVE = ROOT / "native" / "yamnet"
BINARY = NATIVE / "bin" / "autorecord-yamnet.exe"


@unittest.skipUnless(BINARY.is_file(), "Build the native worker first")
class NativeDetectorTests(unittest.TestCase):
    def run_worker(self, audio):
        return subprocess.run([str(BINARY), str(NATIVE / "models")], input=audio,
                              capture_output=True, timeout=30)

    def test_standalone_protocol_and_incomplete_input(self):
        result = self.run_worker(bytes(16000 * 4))
        self.assertEqual(result.returncode, 0, result.stderr)
        ready, output = [json.loads(line) for line in result.stdout.splitlines()]
        self.assertEqual(ready, {"ready": True})
        self.assertEqual(len(output["scores"]), 2)
        self.assertTrue(all(len(row) == 521 for row in output["scores"]))
        self.assertTrue(all(0 <= value <= 1 for row in output["scores"] for value in row))
        self.assertNotEqual(self.run_worker(b"x").returncode, 0)
        self.assertNotEqual(self.run_worker(struct.pack("<f", float("nan")) + bytes(15999 * 4)).returncode, 0)

    def test_default_engine_never_imports_tensorflow(self):
        script = """
import os, sys
os.environ['AUTORECORD_INFERENCE'] = 'native'
import numpy as np
from detector import load_yamnet
model, names, indices = load_yamnet()
try:
    assert len(names) == 521 and len(indices) == 6
    assert model(np.zeros(16000, np.float32))[0].shape == (2, 521)
    assert not any(key.startswith(('tensorflow', 'tf_keras', 'keras')) for key in sys.modules)
    try:
        model(np.zeros(10, np.float32))
    except ValueError:
        pass
    else:
        raise AssertionError('Invalid audio accepted')
finally:
    model.close()
assert model.process.poll() is not None
"""
        result = subprocess.run([sys.executable, "-c", script], cwd=ROOT,
                                capture_output=True, timeout=30)
        self.assertEqual(result.returncode, 0, result.stderr)


if __name__ == "__main__":
    unittest.main()
