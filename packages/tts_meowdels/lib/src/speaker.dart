import 'dart:async';
import 'dart:collection';
import 'dart:io';
import 'dart:isolate';
import 'dart:typed_data';

import 'package:sherpa_onnx/sherpa_onnx.dart' as sherpa;
import 'package:tts_meowdels/src/kokoro_config.dart';
import 'package:tts_meowdels/src/kokoro_model.dart';
import 'package:tts_meowdels/src/kokoro_times.dart';
import 'package:tts_meowdels/src/spoken_runs.dart';
import 'package:tts_meowdels/src/track.dart';
import 'package:tts_meowdels/src/voice/voice.dart';

/// Why speaking failed, as [SpeakException.kind].
enum SpeakKind {
  /// The text is empty or holds no word.
  nothingToSay,

  /// A file of the model is missing or does not load.
  model,

  /// A file of the word data is missing or is broken.
  words,

  /// The WAV file cannot be written.
  output,

  /// sherpa-onnx fails while it speaks.
  engine,

  /// The speaker was closed, or its isolate died.
  closed,
}

/// A failure to speak a text. Its [message] never holds a piece of the text.
final class SpeakException implements Exception {
  const new(this.kind, this.message);

  final SpeakKind kind;
  final String message;

  @override
  String toString() => 'SpeakException(${kind.name}): $message';
}

/// One spoken text: its audio, written to the file `out`, and the track that
/// follows it.
final class Speech {
  const new _({required this.length, required this.track});

  /// How long the audio runs.
  final Duration length;

  /// What the voice says while the audio plays. It completes once the words'
  /// times are worked out after the audio is written, and fails with an
  /// [SpeakException] when they cannot be or the speaker closes.
  final Future<Track> track;
}

/// Kokoro on an isolate of its own: the model and the word data load on the
/// first text that needs them and stay loaded; a text renders in the isolate,
/// and the track of each text is worked out after its audio, behind any text
/// asked for meanwhile.
final class Speaker {
  new _(this._requests, this._stopPath);

  static var _nextStop = 0;

  /// Starts a speaker on an isolate of its own.
  static Future<Speaker> spawn() async {
    final stopPath =
        '${Directory.systemTemp.path}${Platform.pathSeparator}'
        'tts_meowdels-$pid-${DateTime.now().microsecondsSinceEpoch}-'
        '${_nextStop++}';
    final ready = ReceivePort();
    final gone = ReceivePort();
    final isolate = await Isolate.spawn(
      _serve,
      (ready.sendPort, stopPath),
      debugName: 'tts_meowdels',
      onExit: gone.sendPort,
      onError: gone.sendPort,
    );
    final started = Completer<SendPort>();
    Speaker? speaker;
    var stopped = false;
    gone.listen((_) {
      if (speaker case final current?) {
        current._onStopped();
      } else {
        stopped = true;
        if (!started.isCompleted) {
          started.completeError(
            StateError('the speaker isolate did not start'),
          );
        }
      }
    });
    ready.listen((message) {
      if (started.isCompleted) return;
      started.complete(message! as SendPort);
      ready.close();
    });
    final SendPort requests;
    try {
      requests = await started.future;
    } on Object {
      ready.close();
      gone.close();
      isolate.kill(priority: Isolate.immediate);
      rethrow;
    }
    speaker = Speaker._(requests, stopPath)
      .._isolate = isolate
      .._control = gone;
    if (stopped) speaker._onStopped();
    return speaker;
  }

  final SendPort _requests;
  final String _stopPath;
  final Set<_Pending> _pending = {};
  Isolate? _isolate;
  ReceivePort? _control;
  Completer<void>? _exited;
  Future<void>? _closing;
  bool _closed = false;
  bool _stopped = false;

  /// Speaks [text] with the model in the folder [model] and the word data in
  /// [words], left out for the same folder as [model], in the voice [voiceId]
  /// (sherpa-onnx's `sid`) at [speed], 0.25 to 4, and writes the WAV file
  /// [out].
  ///
  /// Completes once the audio is on disk. The model and the word data load on
  /// the first text that needs them; when either folder changes, both are read
  /// again, and a folder that fails to load leaves the ones loaded before in
  /// place.
  Future<Speech> speak(
    String text, {
    required String model,
    required String out,
    String? words,
    int voiceId = 0,
    double speed = 1,
  }) {
    // Far outside, sherpa-onnx fills the memory or ends the process.
    if (!(speed >= 0.25 && speed <= 4)) {
      return Future<Speech>.error(
        const SpeakException(SpeakKind.engine, 'the speed must be 0.25 to 4'),
      );
    }
    if (_closed || _stopped) {
      return Future<Speech>.error(
        SpeakException(
          SpeakKind.closed,
          _closed ? 'the speaker is closed' : 'the speaker stopped',
        ),
      );
    }
    final port = ReceivePort();
    final pending = _Pending(
      _Render(
        text: text,
        model: model,
        words: words ?? model,
        voiceId: voiceId,
        speed: speed,
        out: out,
        reply: port.sendPort,
      ),
      port,
    );
    _pending.add(pending);
    port.listen((message) {
      switch (message) {
        case _AudioReply(:final lengthMs):
          if (!pending.speech.isCompleted) {
            // A track nobody listens for fails without reaching the zone.
            pending.track.future.ignore();
            pending.speech.complete(
              Speech._(
                length: Duration(milliseconds: lengthMs),
                track: pending.track.future,
              ),
            );
          }
        case _TrackReply(:final words, :final cutMs, :final loudness):
          _finish(pending);
          if (!pending.track.isCompleted) {
            pending.track.complete(
              Track(
                words: _stretchWords(words),
                cut: cutMs == null ? null : Duration(milliseconds: cutMs),
                loudness: loudness,
              ),
            );
          }
        case _Failure(:final kind, :final message):
          _finish(pending);
          if (!pending.speech.isCompleted) {
            pending.speech.completeError(SpeakException(kind, message));
          } else if (!pending.track.isCompleted) {
            pending.track.completeError(SpeakException(kind, message));
          }
        case _:
          _finish(pending);
          const failure = SpeakException(
            SpeakKind.engine,
            'the engine failed while speaking',
          );
          if (!pending.speech.isCompleted) {
            pending.speech.completeError(failure);
          } else if (!pending.track.isCompleted) {
            pending.track.completeError(failure);
          }
      }
    });
    _requests.send(pending.render);
    return pending.speech.future;
  }

  /// Ends the isolate: a [speak] or a track that has not come back yet fails
  /// with [SpeakKind.closed] at once, and a [speak] after this fails at once.
  /// The worker stops at the end of the pass it is reading, frees the model
  /// and exits, and this completes after that.
  Future<void> close() {
    if (_closing case final closing?) return closing;
    if (_closed) return Future.value();
    _closed = true;
    return _closing = _close();
  }

  Future<void> _close() async {
    _failPending(SpeakKind.closed, 'the speaker is closed');
    final isolate = _isolate;
    if (_stopped || isolate == null) {
      _isolate = null;
      _control?.close();
      _control = null;
      return;
    }
    final exited = _exited = Completer<void>();
    try {
      File(_stopPath).writeAsBytesSync(const [1], flush: true);
    } on Object {
      // Without the stop file the worker still frees the model and exits when
      // the render it is in ends.
    }
    _requests.send(const _Dispose());
    await exited.future;
    _isolate = null;
    _control?.close();
    _control = null;
    try {
      File(_stopPath).deleteSync();
    } on Object {
      // The worker or an earlier close may have removed it.
    }
  }

  void _onStopped() {
    if (_exited case final exited? when !exited.isCompleted) exited.complete();
    if (_closed || _stopped) return;
    _stopped = true;
    _control?.close();
    _control = null;
    _failPending(SpeakKind.closed, 'the speaker stopped');
  }

  void _finish(_Pending pending) {
    pending.port.close();
    _pending.remove(pending);
  }

  void _failPending(SpeakKind kind, String message) {
    final pending = _pending.toList();
    _pending.clear();
    for (final ask in pending) {
      ask.port.close();
      final failure = SpeakException(kind, message);
      if (!ask.speech.isCompleted) {
        ask.speech.completeError(failure);
      } else if (!ask.track.isCompleted) {
        ask.track.completeError(failure);
      }
    }
  }
}

List<(Stretch, Duration)> _stretchWords(Int32List triplets) => [
  for (var i = 0; i + 2 < triplets.length; i += 3)
    (
      (start: triplets[i], end: triplets[i + 1]),
      Duration(milliseconds: triplets[i + 2]),
    ),
];

final class _Render {
  const new({
    required this.text,
    required this.model,
    required this.words,
    required this.voiceId,
    required this.speed,
    required this.out,
    required this.reply,
  });

  final String text;
  final String model;
  final String words;
  final int voiceId;
  final double speed;
  final String out;
  final SendPort reply;
}

final class _Pending {
  new(this.render, this.port);

  final _Render render;
  final ReceivePort port;
  final Completer<Speech> speech = Completer();
  final Completer<Track> track = Completer();
}

final class _AudioReply {
  const new(this.lengthMs);

  final int lengthMs;
}

final class _TrackReply {
  const new(this.words, this.cutMs, this.loudness);

  final Int32List words;
  final int? cutMs;
  final Uint8List loudness;
}

final class _Failure {
  const new(this.kind, this.message);

  final SpeakKind kind;
  final String message;
}

final class _Dispose {
  const new();
}

void _serve((SendPort, String) start) {
  final (ready, stopPath) = start;
  final requests = ReceivePort();
  ready.send(requests.sendPort);
  final renderer = _Renderer(stopPath);
  // Each step runs one render, or one track when no render waits, and a
  // request that came during a step is read before the next step: a render
  // waits for no track but one already under way when it came.
  final asked = Queue<_Render>();
  final tracks = Queue<void Function()>();
  var due = false;
  void step() {
    due = false;
    if (asked.isNotEmpty) {
      final render = asked.removeFirst();
      if (renderer.render(render) case final track?) tracks.add(track);
    } else if (tracks.isNotEmpty) {
      tracks.removeFirst()();
    }
    if (asked.isNotEmpty || tracks.isNotEmpty) {
      due = true;
      Timer.run(step);
    }
  }

  requests.listen((message) {
    if (message is _Dispose) {
      asked.clear();
      tracks.clear();
      renderer.free();
      requests.close();
      try {
        File(stopPath).deleteSync();
      } on Object {
        // It may already be gone.
      }
      return;
    }
    asked.add(message! as _Render);
    if (!due) {
      due = true;
      Timer.run(step);
    }
  });
}

/// Kokoro and the voice on the worker's isolate, loaded on the first render.
final class _Renderer {
  new(this._stopPath);

  final String _stopPath;
  sherpa.OfflineTts? _tts;
  late Voice _voice;
  String? _modelDir;
  String? _wordsDir;
  bool _bound = false;

  bool get _interrupted => File(_stopPath).existsSync();

  /// Frees what the native model holds.
  void free() {
    try {
      _tts?.free();
    } on Object {
      // The isolate is ending anyway.
    }
    _tts = null;
  }

  /// Renders [render], sends its reply the audio's length or why it failed,
  /// and returns what sends its track, after it.
  void Function()? render(_Render render) {
    try {
      if (render.text.trim().isEmpty) {
        throw const SpeakException(SpeakKind.nothingToSay, 'the text is empty');
      }
      if (_interrupted) return null;
      final (tts, voice) = _loaded(render.model, render.words);
      if (_interrupted) return null;
      final reading = _read(voice, render.text);
      if (_interrupted) return null;
      final speech = _speak(
        tts,
        reading,
        render.voiceId,
        render.speed,
        () => _interrupted,
      );
      if (_interrupted) return null;
      if (!_write(render.out, speech)) {
        throw const SpeakException(
          SpeakKind.output,
          'the audio file could not be written',
        );
      }
      render.reply.send(_AudioReply(speech.ms(speech.samples.length)));
      return () {
        if (_interrupted) return;
        _track(render, reading, speech, voice.wordsOf);
      };
    } on SpeakException catch (e) {
      if (!_interrupted) render.reply.send(_Failure(e.kind, e.message));
      return null;
    } on Object {
      // The type alone: a message could hold a word of the text.
      if (!_interrupted) {
        render.reply.send(
          const _Failure(SpeakKind.engine, 'the engine failed while speaking'),
        );
      }
      return null;
    }
  }

  /// The TTS and the voice, loaded from the folders [model] and [words] when
  /// they are not the loaded ones. The model is looked at before the words,
  /// and a folder that fails to load leaves the ones loaded before in place.
  (sherpa.OfflineTts, Voice) _loaded(String model, String words) {
    if (_tts case final tts? when _modelDir == model && _wordsDir == words) {
      return (tts, _voice);
    }
    if (!_bound) {
      try {
        sherpa.initBindings();
      } on Object {
        throw const SpeakException(
          SpeakKind.engine,
          'the engine could not start',
        );
      }
      _bound = true;
    }
    for (final name in const ['model.w8.onnx', 'voices.bin', 'tokens.txt']) {
      if (!File('$model/$name').existsSync()) {
        throw const SpeakException(
          SpeakKind.model,
          'a model file is missing or does not load',
        );
      }
    }
    try {
      checkKokoroModel(model);
    } on Object {
      throw const SpeakException(
        SpeakKind.model,
        'the model could not be loaded',
      );
    }
    final sherpa.OfflineTts nextTts;
    try {
      nextTts = sherpa.OfflineTts(kokoroConfig(model));
    } on Object {
      throw const SpeakException(
        SpeakKind.model,
        'the model could not be loaded',
      );
    }
    final Voice nextVoice;
    try {
      nextVoice = Voice.load(words);
    } on Object catch (e) {
      nextTts.free();
      final message = e is FormatException ? e.message : null;
      if (message is String &&
          RegExp(r'^names\.tsv line \d+: ').hasMatch(message)) {
        throw SpeakException(SpeakKind.words, message);
      }
      throw const SpeakException(
        SpeakKind.words,
        'a word file is missing or is broken',
      );
    }
    _tts?.free();
    _tts = nextTts;
    _voice = nextVoice;
    _modelDir = model;
    _wordsDir = words;
    return (nextTts, nextVoice);
  }

  /// What Kokoro says for [text]. Its failures reach the caller, so none holds
  /// a word of the text.
  static VoiceReading _read(Voice voice, String text) {
    final VoiceReading reading;
    try {
      reading = voice.reading(text);
    } on Object catch (e, stack) {
      Error.throwWithStackTrace(
        const SpeakException(SpeakKind.engine, 'reading the text failed'),
        stack,
      );
    }
    if (reading.passes.isEmpty) {
      throw const SpeakException(
        SpeakKind.nothingToSay,
        'the text holds no word',
      );
    }
    return reading;
  }

  static KokoroSpeech _speak(
    sherpa.OfflineTts tts,
    VoiceReading reading,
    int voiceId,
    double speed,
    bool Function() stopped,
  ) {
    try {
      return kokoroSpeak(
        tts,
        reading.codepoints,
        sid: voiceId,
        speed: speed,
        stop: stopped,
      );
    } on Object {
      throw const SpeakException(
        SpeakKind.engine,
        'the engine failed while speaking',
      );
    }
  }

  static bool _write(String out, KokoroSpeech speech) {
    try {
      return sherpa.writeWave(
        filename: out,
        samples: speech.samples,
        sampleRate: speech.sampleRate,
      );
    } on Object {
      return false;
    }
  }

  static void _track(
    _Render render,
    VoiceReading reading,
    KokoroSpeech speech,
    List<String> Function(String text) wordsOf,
  ) {
    try {
      final track = spokenTrack(render.text, reading, speech, wordsOf);
      final words = Int32List(track.words.length * 3);
      for (var i = 0; i < track.words.length; i++) {
        final (stretch, start) = track.words[i];
        words[i * 3] = stretch.start;
        words[i * 3 + 1] = stretch.end;
        words[i * 3 + 2] = start.inMilliseconds;
      }
      render.reply.send(
        _TrackReply(words, track.cut?.inMilliseconds, track.loudness),
      );
    } on Object {
      render.reply.send(
        const _Failure(SpeakKind.engine, 'the words times failed'),
      );
    }
  }
}
