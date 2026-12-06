import { useEffect, useRef, useState, type MouseEvent } from "react";

type BrushColor = "#2563EB" | "#EF4444" | "#22C55E";

interface CircleCommand {
  kind: "circle";
  x: number;
  y: number;
  r: number;
  color: BrushColor;
}

const CANVAS_WIDTH = 340;
const CANVAS_HEIGHT = 280;
const BRUSH_RADIUS = 8;

export default function CanvasSketchpad() {
  const [cmds, setCmds] = useState<CircleCommand[]>([]);
  const [brush, setBrush] = useState<BrushColor>("#2563EB");
  const canvasRef = useRef<HTMLCanvasElement | null>(null);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    let ctx: CanvasRenderingContext2D | null = null;
    try {
      ctx = canvas.getContext("2d");
    } catch {
      ctx = null;
    }
    if (!ctx) return;
    ctx.clearRect(0, 0, CANVAS_WIDTH, CANVAS_HEIGHT);
    for (const cmd of cmds) {
      ctx.beginPath();
      ctx.arc(cmd.x, cmd.y, cmd.r, 0, Math.PI * 2);
      ctx.fillStyle = cmd.color;
      ctx.fill();
    }
  }, [cmds]);

  const appendStroke = (e: MouseEvent<HTMLCanvasElement>) => {
    const rect = e.currentTarget.getBoundingClientRect();
    const x = e.clientX - rect.left;
    const y = e.clientY - rect.top;
    setCmds((prev) => [
      ...prev,
      { kind: "circle", x, y, r: BRUSH_RADIUS, color: brush },
    ]);
  };

  const handleMouseMove = (e: MouseEvent<HTMLCanvasElement>) => {
    if ((e.buttons & 1) !== 1) return;
    appendStroke(e);
  };

  return (
    <main
      style={{
        boxSizing: "border-box",
        width: "100%",
        maxWidth: 480,
        margin: "0 auto",
        padding: 16,
        fontFamily: "system-ui, -apple-system, sans-serif",
        color: "#0F172A",
      }}
    >
      <header
        style={{
          display: "flex",
          justifyContent: "space-between",
          alignItems: "center",
          flexWrap: "wrap",
          gap: 8,
          marginBottom: 12,
        }}
      >
        <h1
          data-testid="hdr"
          style={{ margin: 0, fontSize: 20, fontWeight: 700 }}
        >
          Sketchpad ({cmds.length} strokes)
        </h1>
        <span
          data-testid="brush"
          style={{
            padding: "4px 8px",
            borderRadius: 6,
            background: "#F1F5F9",
            fontFamily: "monospace",
            fontSize: 13,
            fontWeight: 600,
          }}
        >
          {brush}
        </span>
      </header>

      <div
        style={{
          display: "flex",
          flexWrap: "wrap",
          gap: 8,
          marginBottom: 12,
        }}
      >
        <button
          data-testid="btn-blue"
          type="button"
          onClick={() => setBrush("#2563EB")}
          style={{
            padding: "6px 12px",
            borderRadius: 6,
            border: brush === "#2563EB" ? "2px solid #0F172A" : "1px solid #CBD5E1",
            background: "#2563EB",
            color: "#FFFFFF",
            fontWeight: 600,
            cursor: "pointer",
          }}
        >
          Blue
        </button>
        <button
          data-testid="btn-red"
          type="button"
          onClick={() => setBrush("#EF4444")}
          style={{
            padding: "6px 12px",
            borderRadius: 6,
            border: brush === "#EF4444" ? "2px solid #0F172A" : "1px solid #CBD5E1",
            background: "#EF4444",
            color: "#FFFFFF",
            fontWeight: 600,
            cursor: "pointer",
          }}
        >
          Red
        </button>
        <button
          data-testid="btn-green"
          type="button"
          onClick={() => setBrush("#22C55E")}
          style={{
            padding: "6px 12px",
            borderRadius: 6,
            border: brush === "#22C55E" ? "2px solid #0F172A" : "1px solid #CBD5E1",
            background: "#22C55E",
            color: "#FFFFFF",
            fontWeight: 600,
            cursor: "pointer",
          }}
        >
          Green
        </button>
        <button
          data-testid="btn-clear"
          type="button"
          onClick={() => setCmds([])}
          style={{
            padding: "6px 12px",
            borderRadius: 6,
            border: "1px solid #CBD5E1",
            background: "#FFFFFF",
            color: "#0F172A",
            fontWeight: 600,
            cursor: "pointer",
          }}
        >
          Clear
        </button>
      </div>

      <canvas
        ref={canvasRef}
        data-testid="canvas"
        width={CANVAS_WIDTH}
        height={CANVAS_HEIGHT}
        onClick={appendStroke}
        onMouseMove={handleMouseMove}
        style={{
          display: "block",
          maxWidth: "100%",
          border: "1px solid #CBD5E1",
          borderRadius: 8,
          background: "#FFFFFF",
          cursor: "crosshair",
          touchAction: "none",
        }}
      />
    </main>
  );
}
