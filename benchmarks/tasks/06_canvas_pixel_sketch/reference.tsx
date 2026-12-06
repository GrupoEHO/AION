import React, { useEffect, useRef, useState } from "react";

interface CircleCmd {
  op: "circle";
  cx: number;
  cy: number;
  r: number;
  fill: string;
}

export default function CanvasSketchpad() {
  const [cmds, setCmds] = useState<CircleCmd[]>([]);
  const [brush, setBrush] = useState("#2563EB");
  const canvasRef = useRef<HTMLCanvasElement | null>(null);

  useEffect(() => {
    const cv = canvasRef.current;
    if (!cv) return;
    const ctx = cv.getContext?.("2d");
    if (!ctx) return;
    ctx.fillStyle = "#0F172A";
    ctx.fillRect(0, 0, cv.width, cv.height);
    for (const c of cmds) {
      ctx.beginPath();
      ctx.arc(c.cx, c.cy, c.r, 0, Math.PI * 2);
      ctx.fillStyle = c.fill;
      ctx.fill();
    }
  }, [cmds]);

  const addStroke = (e: React.MouseEvent<HTMLCanvasElement>) => {
    const rect = e.currentTarget.getBoundingClientRect();
    const cx = e.clientX - rect.left;
    const cy = e.clientY - rect.top;
    setCmds((prev) => [...prev, { op: "circle", cx, cy, r: 8, fill: brush }]);
  };

  return (
    <div style={{ padding: 16, background: "#F8FAFC", minHeight: "100vh", textAlign: "center" }}>
      <h1 data-testid="hdr">Lienzo ({cmds.length} trazos)</h1>
      <div data-testid="brush">{brush}</div>
      <canvas
        ref={canvasRef}
        data-testid="canvas"
        width={340}
        height={280}
        style={{ background: "#0F172A", borderRadius: 8 }}
        onClick={addStroke}
        onMouseMove={(e) => {
          if (e.buttons === 1) addStroke(e);
        }}
      />
      <div style={{ display: "flex", gap: 8, justifyContent: "center", marginTop: 12 }}>
        <button data-testid="btn-blue" onClick={() => setBrush("#2563EB")}>Azul</button>
        <button data-testid="btn-red" onClick={() => setBrush("#EF4444")}>Rojo</button>
        <button data-testid="btn-green" onClick={() => setBrush("#22C55E")}>Verde</button>
        <button data-testid="btn-clear" onClick={() => setCmds([])}>Limpiar</button>
      </div>
    </div>
  );
}
