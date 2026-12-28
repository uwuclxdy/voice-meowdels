import 'package:sherpa_onnx/sherpa_onnx.dart' as sherpa;

/// Kokoro read from the dir [model], whose model file `tools/shrink_kokoro.py`
/// made. sherpa-onnx's debug output prints each phoneme it reads, so it stays
/// at its default, off: a text is in no log.
sherpa.OfflineTtsConfig kokoroConfig(String model) => sherpa.OfflineTtsConfig(
  model: sherpa.OfflineTtsModelConfig(
    kokoro: sherpa.OfflineTtsKokoroModelConfig(
      model: '$model/model.w8.onnx',
      voices: '$model/voices.bin',
      tokens: '$model/tokens.txt',
    ),
    numThreads: 2,
  ),
);
