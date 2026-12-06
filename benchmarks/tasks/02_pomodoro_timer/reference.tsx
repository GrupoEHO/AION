import React, { useEffect, useState } from "react";

function fmtTime(secs: number): string {
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  return `${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
}

export default function PomodoroTimer() {
  const total = 10;
  const [left, setLeft] = useState(total);
  const [running, setRunning] = useState(false);
  const [alarmOpen, setAlarmOpen] = useState(false);

  const pct = (left * 100) / total;

  useEffect(() => {
    if (!running) return;
    const id = setInterval(() => {
      setLeft((prev) => {
        if (prev > 1) return prev - 1;
        setRunning(false);
        setAlarmOpen(true);
        return 0;
      });
    }, 1000);
    return () => clearInterval(id);
  }, [running]);

  const handleReset = () => {
    setRunning(false);
    setLeft(total);
    setAlarmOpen(false);
  };

  return (
    <div style={{ padding: 16, background: "#F8FAFC", minHeight: "100vh", textAlign: "center" }}>
      <h1>Pomodoro</h1>
      <div data-testid="clock">{fmtTime(left)}</div>
      <div data-testid="pct">{pct}%</div>
      <progress value={pct} max={100} />
      <div style={{ display: "flex", gap: 12, justifyContent: "center", marginTop: 12 }}>
        <button data-testid="btn-start" onClick={() => setRunning((r) => !r)}>
          Iniciar/Pausa
        </button>
        <button data-testid="btn-reset" onClick={handleReset}>
          Reiniciar
        </button>
      </div>
      {alarmOpen && (
        <div role="dialog" data-testid="modal">
          <p>Sesión completada</p>
          <button onClick={handleReset}>Listo</button>
        </div>
      )}
    </div>
  );
}
