import 'dart:async';
import 'package:flutter/material.dart';

class PomodoroTimerApp extends StatefulWidget {
  const PomodoroTimerApp({super.key});

  @override
  State<PomodoroTimerApp> createState() => _PomodoroTimerAppState();
}

class _PomodoroTimerAppState extends State<PomodoroTimerApp> {
  static const int _total = 10;
  int _left = _total;
  bool _running = false;
  bool _alarmOpen = false;
  Timer? _timer;

  double get _pct => (_left * 100.0) / _total;

  String get _clock {
    final m = (_left ~/ 60).toString().padLeft(2, '0');
    final s = (_left % 60).toString().padLeft(2, '0');
    return '$m:$s';
  }

  void _toggle() {
    setState(() {
      _running = !_running;
      if (_running) {
        _timer?.cancel();
        _timer = Timer.periodic(const Duration(seconds: 1), (_) {
          if (!_running) return;
          setState(() {
            if (_left > 1) {
              _left -= 1;
            } else {
              _left = 0;
              _running = false;
              _alarmOpen = true;
              _timer?.cancel();
            }
          });
        });
      } else {
        _timer?.cancel();
      }
    });
  }

  void _reset() {
    _timer?.cancel();
    setState(() {
      _running = false;
      _left = _total;
      _alarmOpen = false;
    });
  }

  @override
  void dispose() {
    _timer?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      home: Scaffold(
        backgroundColor: const Color(0xFFF8FAFC),
        body: Stack(
          children: [
            Center(
              child: Column(
                mainAxisSize: MainAxisSize.min,
                children: [
                  const Text('Pomodoro', style: TextStyle(fontSize: 22, fontWeight: FontWeight.bold)),
                  const SizedBox(height: 16),
                  SizedBox(
                    width: 120,
                    height: 120,
                    child: CircularProgressIndicator(value: _pct / 100.0, strokeWidth: 10),
                  ),
                  const SizedBox(height: 12),
                  Text(_clock, key: const Key('clock'), style: const TextStyle(fontSize: 28, fontWeight: FontWeight.bold)),
                  Text('${_pct.toInt()}%', key: const Key('pct')),
                  const SizedBox(height: 12),
                  SizedBox(width: 240, child: LinearProgressIndicator(value: _pct / 100.0)),
                  const SizedBox(height: 16),
                  Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      ElevatedButton(key: const Key('btn-start'), onPressed: _toggle, child: const Text('Iniciar/Pausa')),
                      const SizedBox(width: 12),
                      ElevatedButton(key: const Key('btn-reset'), onPressed: _reset, child: const Text('Reiniciar')),
                    ],
                  ),
                ],
              ),
            ),
            if (_alarmOpen)
              Center(
                child: Card(
                  key: const Key('modal'),
                  child: Padding(
                    padding: const EdgeInsets.all(20),
                    child: Column(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        const Text('Sesión completada'),
                        ElevatedButton(onPressed: _reset, child: const Text('Listo')),
                      ],
                    ),
                  ),
                ),
              ),
          ],
        ),
      ),
    );
  }
}
