"""Export YAMNet classifier plus the exact preprocessing constants for Rust."""
import os
from pathlib import Path
import shutil
import sys

os.environ.setdefault("TF_CPP_MIN_LOG_LEVEL", "2")
os.environ["AUTORECORD_INFERENCE"] = "tensorflow"
ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))
import flatbuffers
import numpy as np
import tensorflow as tf
from tensorflow.lite.python import schema_py_generated as schema
from detector import load_yamnet

OUT = Path(__file__).parent / "models"
OUT.mkdir(exist_ok=True)
model, _, _ = load_yamnet()
saved = next((ROOT / ".model-cache").glob("*/saved_model.pb")).parent
converter = tf.lite.TFLiteConverter.from_saved_model(str(saved))
converter.target_spec.supported_ops = [tf.lite.OpsSet.TFLITE_BUILTINS]
full = converter.convert()
graph = schema.ModelT.InitFromObj(schema.Model.GetRootAsModel(full, 0))
subgraph = graph.subgraphs[0]
first_conv = next(i for i, op in enumerate(subgraph.operators)
                  if graph.operatorCodes[op.opcodeIndex].builtinCode == schema.BuiltinOperator.CONV_2D)
input_index = int(subgraph.operators[first_conv].inputs[0])
score_index = next(int(i) for i in subgraph.outputs if subgraph.tensors[i].shape[-1] == 521)
subgraph.inputs = np.array([input_index], dtype=np.int32)
subgraph.outputs = np.array([score_index], dtype=np.int32)
subgraph.operators = subgraph.operators[first_conv:]
subgraph.tensors[input_index].shape = np.array([1, 96, 64, 1], dtype=np.int32)
subgraph.tensors[input_index].shapeSignature = np.array([1, 96, 64, 1], dtype=np.int32)
graph.signatureDefs = []
builder = flatbuffers.Builder(0)
builder.Finish(graph.Pack(builder), file_identifier=b"TFL3")
classifier = bytes(builder.Output())
temporary = ROOT / ".setup-temp" / "yamnet"
temporary.mkdir(parents=True, exist_ok=True)
classifier_path = temporary / "classifier.tflite"
classifier_path.write_bytes(classifier)
tf.signal.linear_to_mel_weight_matrix(64, 257, 16000, 125, 7500).numpy().astype("<f4").tofile(OUT / "mel.f32le")
tf.signal.hann_window(400, periodic=True).numpy().astype("<f4").tofile(OUT / "hann.f32le")
shutil.copyfile(model.class_map_path().numpy().decode(), OUT / "yamnet_class_map.csv")

# Check the separated classifier before introducing a second runtime.
interpreter = tf.lite.Interpreter(model_content=classifier)
interpreter.allocate_tensors()
audio = np.random.default_rng(42).normal(0, .03, 16000).astype(np.float32)
reference, _, spectrogram = model(audio)
patches = tf.signal.frame(spectrogram, 96, 48, axis=0).numpy()
scores = []
for patch in patches:
    interpreter.set_tensor(input_index, patch[None, :, :, None])
    interpreter.invoke()
    scores.append(interpreter.get_tensor(score_index)[0])
error = float(np.max(np.abs(reference.numpy() - scores)))
assert error < .001, error
print(f"Classifier: {len(classifier):,} bytes; split score error: {error}")
import tf2onnx
tf2onnx.convert.from_tflite(str(classifier_path), opset=17, output_path=str(OUT / "classifier.onnx"))
print(f"ONNX classifier: {(OUT / 'classifier.onnx').stat().st_size:,} bytes")
