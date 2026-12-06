import 'package:flutter/material.dart';

void main() {
  runApp(const CanvasSketchpadApp());
}

class CanvasSketchpadApp extends StatelessWidget {
  const CanvasSketchpadApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'Canvas Sketchpad',
      debugShowCheckedModeBanner: false,
      theme: ThemeData(
        colorScheme: ColorScheme.fromSeed(seedColor: const Color(0xFF2563EB)),
        useMaterial3: true,
      ),
      home: const _CanvasSketchpadHome(),
    );
  }
}

class _CanvasSketchpadHome extends StatefulWidget {
  const _CanvasSketchpadHome();

  @override
  State<_CanvasSketchpadHome> createState() => _CanvasSketchpadHomeState();
}

class _CanvasSketchpadHomeState extends State<_CanvasSketchpadHome> {
  final List<Map<String, dynamic>> _cmds = [];
  String _brush = '#2563EB';

  void _addCircle(Offset position) {
    if (position.dx < 0 ||
        position.dy < 0 ||
        position.dx > 340 ||
        position.dy > 280) {
      return;
    }
    setState(() {
      _cmds.add(<String, dynamic>{
        'type': 'circle',
        'x': position.dx,
        'y': position.dy,
        'r': 8.0,
        'color': _brush,
      });
    });
  }

  void _clear() {
    setState(() {
      _cmds.clear();
    });
  }

  static Color _parseHex(String hex) {
    final cleaned = hex.replaceFirst('#', '');
    final value = int.tryParse(cleaned, radix: 16) ?? 0x2563EB;
    return Color(0xFF000000 | value);
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text('Interactive Canvas Sketchpad'),
      ),
      body: SafeArea(
        child: Center(
          child: SingleChildScrollView(
            padding: const EdgeInsets.all(16),
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 480),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Wrap(
                    spacing: 12,
                    runSpacing: 8,
                    crossAxisAlignment: WrapCrossAlignment.center,
                    alignment: WrapAlignment.center,
                    children: [
                      Text(
                        'Lienzo (${_cmds.length} trazos)',
                        style: Theme.of(context).textTheme.titleMedium,
                      ),
                      Chip(
                        avatar: CircleAvatar(
                          backgroundColor: _parseHex(_brush),
                          radius: 8,
                        ),
                        label: Text(_brush),
                      ),
                    ],
                  ),
                  const SizedBox(height: 12),
                  Container(
                    width: 340,
                    height: 280,
                    decoration: BoxDecoration(
                      color: Colors.white,
                      border: Border.all(color: const Color(0xFFCBD5E1)),
                      borderRadius: BorderRadius.circular(8),
                    ),
                    child: ClipRRect(
                      borderRadius: BorderRadius.circular(8),
                      child: GestureDetector(
                        key: const Key('canvas'),
                        behavior: HitTestBehavior.opaque,
                        onTapUp: (details) => _addCircle(details.localPosition),
                        onPanUpdate: (details) =>
                            _addCircle(details.localPosition),
                        child: CustomPaint(
                          size: const Size(340, 280),
                          painter: _SketchPainter(List.of(_cmds)),
                        ),
                      ),
                    ),
                  ),
                  const SizedBox(height: 14),
                  Wrap(
                    spacing: 8,
                    runSpacing: 8,
                    alignment: WrapAlignment.center,
                    children: [
                      ElevatedButton(
                        key: const Key('btn-blue'),
                        style: ElevatedButton.styleFrom(
                          backgroundColor: const Color(0xFF2563EB),
                          foregroundColor: Colors.white,
                        ),
                        onPressed: () => setState(() => _brush = '#2563EB'),
                        child: const Text('Blue'),
                      ),
                      ElevatedButton(
                        key: const Key('btn-red'),
                        style: ElevatedButton.styleFrom(
                          backgroundColor: const Color(0xFFEF4444),
                          foregroundColor: Colors.white,
                        ),
                        onPressed: () => setState(() => _brush = '#EF4444'),
                        child: const Text('Red'),
                      ),
                      ElevatedButton(
                        key: const Key('btn-green'),
                        style: ElevatedButton.styleFrom(
                          backgroundColor: const Color(0xFF22C55E),
                          foregroundColor: Colors.white,
                        ),
                        onPressed: () => setState(() => _brush = '#22C55E'),
                        child: const Text('Green'),
                      ),
                      OutlinedButton(
                        key: const Key('btn-clear'),
                        onPressed: _clear,
                        child: const Text('Clear'),
                      ),
                    ],
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}

class _SketchPainter extends CustomPainter {
  final List<Map<String, dynamic>> commands;

  _SketchPainter(this.commands);

  static Color _parseHex(String hex) {
    final cleaned = hex.replaceFirst('#', '');
    final value = int.tryParse(cleaned, radix: 16) ?? 0x2563EB;
    return Color(0xFF000000 | value);
  }

  @override
  void paint(Canvas canvas, Size size) {
    for (final cmd in commands) {
      if (cmd['type'] == 'circle') {
        final x = (cmd['x'] as num).toDouble();
        final y = (cmd['y'] as num).toDouble();
        final r = (cmd['r'] as num).toDouble();
        final colorHex = cmd['color'] as String? ?? '#2563EB';
        final paint = Paint()
          ..color = _parseHex(colorHex)
          ..style = PaintingStyle.fill;
        canvas.drawCircle(Offset(x, y), r, paint);
      }
    }
  }

  @override
  bool shouldRepaint(covariant _SketchPainter oldDelegate) {
    return oldDelegate.commands.length != commands.length;
  }
}
