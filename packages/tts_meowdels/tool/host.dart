import 'dart:convert';
import 'dart:ffi';
import 'dart:io';

import 'package:sherpa_onnx/sherpa_onnx.dart' as sherpa;
import 'package:tts_meowdels/kokoro.dart';

/// The folder of the model at the root of the repository, when the environment
/// does not name one.
const modelPath = '../../dist/kokoro-82m-timed';

/// The folder of the float32 model at the root of the repository, when the
/// environment does not name one.
const float32Path = '../../.cache/kokoro-en-v0_19';

/// The model folder named by `TTS_MEOWDELS_MODEL`, else [modelPath]: null when
/// it is not there.
String? findModel() => _find('TTS_MEOWDELS_MODEL', modelPath, 'model.w8.onnx');

/// The float32 model folder named by `TTS_MEOWDELS_FLOAT32`, else
/// [float32Path]: null when it is not there.
String? findFloat32() =>
    _find('TTS_MEOWDELS_FLOAT32', float32Path, 'model.onnx');

String? _find(String variable, String fallback, String file) {
  final named = Platform.environment[variable];
  final dir = named != null && named.isNotEmpty ? named : fallback;
  return File('$dir/$file').existsSync() ? dir : null;
}

/// The dir of sherpa-onnx's library for this computer, as `initBindings` wants
/// it, from the resolved packages.
String hostLibrary() {
  final text = File('.dart_tool/package_config.json').readAsStringSync();
  final config = jsonDecode(text) as Map<String, Object?>;
  final os = Platform.operatingSystem;
  final package = (config['packages']! as List<Object?>)
      .cast<Map<String, Object?>>()
      .singleWhere((package) => package['name'] == 'sherpa_onnx_$os');
  final root = Uri.parse(package['rootUri']! as String).toFilePath();
  return switch (Abi.current()) {
    Abi.linuxX64 => '$root/linux/x64',
    Abi.linuxArm64 => '$root/linux/aarch64',
    Abi.windowsX64 => '$root/windows/x64',
    Abi.windowsArm64 => '$root/windows/arm64',
    _ => '$root/$os',
  };
}

/// Renders [phonemes], one list per pass, into the WAV file [out] with the
/// model in [model].
void render(List<List<int>> phonemes, String out, String model) {
  sherpa.initBindings(hostLibrary());
  final tts = sherpa.OfflineTts(kokoroConfig(model));
  final KokoroSpeech speech;
  try {
    speech = kokoroSpeak(tts, phonemes);
  } finally {
    tts.free();
  }
  final written = sherpa.writeWave(
    filename: out,
    samples: speech.samples,
    sampleRate: speech.sampleRate,
  );
  if (!written) throw FileSystemException('could not write the audio', out);
}
