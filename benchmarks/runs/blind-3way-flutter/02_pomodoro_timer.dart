import 'dart:async';
import 'package:flutter/material.dart';

void main() {
  runApp(const PomodoroTimerApp());
}

class PomodoroTimerApp extends StatelessWidget {
  const PomodoroTimerApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'Pomodoro Focus Timer',
      debugShowCheckedModeBanner: false,
      theme: ThemeData(
        colorScheme: ColorScheme.fromSeed(seedColor: const Color(0xFFDC2626)),
        useMaterial3: true,
      ),
      home: const _PomodoroTimerHome(),
    );
  }
}

class _PomodoroTimerHome extends StatefulWidget {
  const _PomodoroTimerHome();

  @override
  State<_PomodoroTimerHome> createState() => _PomodoroTimerHomeState();
}

class _PomodoroTimerHomeState extends State<_PomodoroTimerHome> {
  int _total = 10;
  int _left = 10;
  bool _running = false;
  bool _alarmOpen = false;
  Timer? _timer;

  int get _pct => _total > 0 ? (_left * 100 / _total).round() : 0;

  double get _progress => _total > 0 ? (_left / _total).clamp(0.0, 1.0) : 0.0;

  String _formatTime(int seconds) {
    final mins = (seconds ~/ 60).toString().padLeft(2, '0');
    final secs = (seconds % 60).toString().padLeft(2, '0');
    return '$mins:$secs';
  }

  @override
  void dispose() {
    _timer?.cancel();
    super.dispose();
  }

  void _toggleStartPause() {
    if (_running) {
      _timer?.cancel();
      _timer = null;
      setState(() {
        _running = false;
      });
    } else {
      setState(() {
        if (_left == 0) {
          _left = _total;
        }
        _alarmOpen = false;
        _running = true;
      });
      _timer?.cancel();
      _timer = Timer.periodic(const Duration(seconds: 1), (_) => _onTick());
    }
  }

  void _onTick() {
    if (!mounted) return;
    setState(() {
      if (_running && _left > 0) {
        _left -= 1;
      }
      if (_running && _left == 0) {
        _running = false;
        _timer?.cancel();
        _timer = null;
        _alarmOpen = true;
      }
    });
  }

  void _reset() {
    _timer?.cancel();
    _timer = null;
    setState(() {
      _running = false;
      _left = _total;
      _alarmOpen = false;
    });
  }

  void _setDuration(int seconds) {
    _timer?.cancel();
    _timer = null;
    setState(() {
      _total = seconds;
      _left = seconds;
      _running = false;
      _alarmOpen = false;
    });
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text('Pomodoro Focus Timer'),
      ),
      body: Stack(
        children: [
          SafeArea(
            child: Center(
              child: SingleChildScrollView(
                padding: const EdgeInsets.all(20),
                child: ConstrainedBox(
                  constraints: const BoxConstraints(maxWidth: 480),
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    crossAxisAlignment: CrossAxisAlignment.center,
                    children: [
                      SizedBox(
                        width: 180,
                        height: 180,
                        child: Stack(
                          fit: StackFit.expand,
                          children: [
                            CircularProgressIndicator(
                              value: _progress,
                              strokeWidth: 12,
                              backgroundColor: const Color(0xFFE5E7EB),
                            ),
                            Center(
                              child: Column(
                                mainAxisSize: MainAxisSize.min,
                                children: [
                                  Text(
                                    _formatTime(_left),
                                    style: Theme.of(context)
                                        .textTheme
                                        .headlineLarge
                                        ?.copyWith(fontWeight: FontWeight.bold),
                                  ),
                                  const SizedBox(height: 4),
                                  Text(
                                    '$_pct%',
                                    style:
                                        Theme.of(context).textTheme.titleMedium,
                                  ),
                                ],
                              ),
                            ),
                          ],
                        ),
                      ),
                      const SizedBox(height: 20),
                      ClipRRect(
                        borderRadius: BorderRadius.circular(8),
                        child: LinearProgressIndicator(
                          value: _progress,
                          minHeight: 10,
                        ),
                      ),
                      const SizedBox(height: 20),
                      Wrap(
                        spacing: 12,
                        runSpacing: 8,
                        alignment: WrapAlignment.center,
                        children: [
                          ElevatedButton.icon(
                            key: const Key('btn-start'),
                            onPressed: _toggleStartPause,
                            icon: Icon(
                              _running ? Icons.pause : Icons.play_arrow,
                            ),
                            label: Text(_running ? 'Pause' : 'Start'),
                          ),
                          OutlinedButton.icon(
                            key: const Key('btn-reset'),
                            onPressed: _reset,
                            icon: const Icon(Icons.refresh),
                            label: const Text('Reset'),
                          ),
                        ],
                      ),
                      const SizedBox(height: 16),
                      Wrap(
                        spacing: 8,
                        runSpacing: 8,
                        alignment: WrapAlignment.center,
                        children: [
                          ChoiceChip(
                            label: const Text('10s'),
                            selected: _total == 10,
                            onSelected: (_) => _setDuration(10),
                          ),
                          ChoiceChip(
                            label: const Text('5m'),
                            selected: _total == 300,
                            onSelected: (_) => _setDuration(300),
                          ),
                          ChoiceChip(
                            label: const Text('25m'),
                            selected: _total == 1500,
                            onSelected: (_) => _setDuration(1500),
                          ),
                        ],
                      ),
                    ],
                  ),
                ),
              ),
            ),
          ),
          if (_alarmOpen)
            Positioned.fill(
              child: Container(
                key: const Key('modal'),
                color: const Color(0x88000000),
                alignment: Alignment.center,
                child: Card(
                  margin: const EdgeInsets.all(24),
                  child: Padding(
                    padding: const EdgeInsets.all(24),
                    child: Column(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        const Icon(
                          Icons.notifications_active,
                          size: 40,
                          color: Color(0xFFDC2626),
                        ),
                        const SizedBox(height: 12),
                        Text(
                          'Session Complete!',
                          style: Theme.of(context).textTheme.titleLarge,
                        ),
                        const SizedBox(height: 8),
                        const Text('Your Pomodoro focus session has finished.'),
                        const SizedBox(height: 16),
                        ElevatedButton(
                          key: const Key('btn-close-modal'),
                          onPressed: () {
                            setState(() => _alarmOpen = false);
                          },
                          child: const Text('Dismiss'),
                        ),
                      ],
                    ),
                  ),
                ),
              ),
            ),
        ],
      ),
    );
  }
}
