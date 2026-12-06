import 'package:flutter/material.dart';

class StrokeCircle {
  final Offset center;
  final double radius;
  final Color color;

  StrokeCircle(this.center, this.radius, this.color);
}

class _SketchPainter extends CustomPainter {
  final List<StrokeCircle> strokes;
  _SketchPainter(this.strokes);

  @override
  void paint(Canvas canvas, Size size) {
    canvas.drawRect(Offset.zero & size, Paint()..color = const Color(0xFF0F172A));
    for (final s in strokes) {
      canvas.drawCircle(s.center, s.radius, Paint()..color = s.color);
    }
  }

  @override
  bool shouldRepaint(covariant _SketchPainter oldDelegate) => true;
}

class CanvasSketchpadApp extends StatefulWidget {
  const CanvasSketchpadApp({super.key});

  @override
  State<CanvasSketchpadApp> createState() => _CanvasSketchpadAppState();
}

class _CanvasSketchpadAppState extends State<CanvasSketchpadApp> {
  final List<StrokeCircle> _strokes = [];
  String _brushHex = '#2563EB';
  Color _brushColor = const Color(0xFF2563EB);

  void _addStroke(Offset pos) {
    setState(() {
      _strokes.add(StrokeCircle(pos, 8.0, _brushColor));
    });
  }

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      home: Scaffold(
        backgroundColor: const Color(0xFFF8FAFC),
        body: SafeArea(
          child: Column(
            children: [
              Text(
                'Lienzo (${_strokes.length} trazos)',
                key: const Key('hdr'),
                style: const TextStyle(fontSize: 20, fontWeight: FontWeight.bold),
              ),
              Text(_brushHex, key: const Key('brush')),
              const SizedBox(height: 12),
              GestureDetector(
                key: const Key('canvas'),
                onTapDown: (d) => _addStroke(d.localPosition),
                onPanUpdate: (d) => _addStroke(d.localPosition),
                child: CustomPaint(
                  size: const Size(340, 280),
                  painter: _SketchPainter(_strokes),
                ),
              ),
              const SizedBox(height: 12),
              Row(
                mainAxisAlignment: MainAxisAlignment.center,
                children: [
                  ElevatedButton(
                    key: const Key('btn-blue'),
                    onPressed: () => setState(() {
                      _brushHex = '#2563EB';
                      _brushColor = const Color(0xFF2563EB);
                    }),
                    child: const Text('Azul'),
                  ),
                  const SizedBox(width: 8),
                  ElevatedButton(
                    key: const Key('btn-red'),
                    onPressed: () => setState(() {
                      _brushHex = '#EF4444';
                      _brushColor = const Color(0xFFEF4444);
                    }),
                    child: const Text('Rojo'),
                  ),
                  const SizedBox(width: 8),
                  ElevatedButton(
                    key: const Key('btn-green'),
                    onPressed: () => setState(() {
                      _brushHex = '#22C55E';
                      _brushColor = const Color(0xFF22C55E);
                    }),
                    child: const Text('Verde'),
                  ),
                  const SizedBox(width: 8),
                  ElevatedButton(
                    key: const Key('btn-clear'),
                    onPressed: () => setState(() => _strokes.clear()),
                    child: const Text('Limpiar'),
                  ),
                ],
              ),
            ],
          ),
        ),
      ),
    );
  }
}
