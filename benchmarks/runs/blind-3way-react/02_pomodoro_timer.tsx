import { useCallback, useEffect, useState } from "react";

function formatTime(totalSeconds: number): string {
  const safe = Math.max(0, Math.floor(totalSeconds));
  const mins = Math.floor(safe / 60);
  const secs = safe % 60;
  return `${String(mins).padStart(2, "0")}:${String(secs).padStart(2, "0")}`;
}

function triggerBeep(): void {
  try {
    const AudioCtx =
      typeof window !== "undefined"
        ? window.AudioContext ||
          (window as unknown as { webkitAudioContext?: typeof AudioContext })
            .webkitAudioContext
        : undefined;
    if (!AudioCtx) return;
    const ctx = new AudioCtx();
    const osc = ctx.createOscillator();
    osc.type = "sine";
    osc.frequency.setValueAtTime(880, ctx.currentTime);
    osc.connect(ctx.destination);
    osc.start();
    osc.stop(ctx.currentTime + 0.15);
  } catch {
    // Ignore audio errors in headless environments
  }
}

function triggerNotify(message: string): void {
  try {
    if (
      typeof Notification !== "undefined" &&
      Notification.permission === "granted"
    ) {
      new Notification(message);
    }
  } catch {
    // Ignore notification errors
  }
}

export default function PomodoroTimer() {
  const [total, setTotal] = useState<number>(10);
  const [left, setLeft] = useState<number>(10);
  const [running, setRunning] = useState<boolean>(false);
  const [alarmOpen, setAlarmOpen] = useState<boolean>(false);

  const pct = total > 0 ? Math.round((left * 100) / total) : 0;

  const resetTimer = useCallback(() => {
    setRunning(false);
    setAlarmOpen(false);
    setLeft(total);
  }, [total]);

  useEffect(() => {
    if (!running) return;
    const id = window.setInterval(() => {
      setLeft((prev) => (prev > 0 ? prev - 1 : 0));
    }, 1000);
    return () => window.clearInterval(id);
  }, [running]);

  useEffect(() => {
    if (running && left === 0) {
      triggerBeep();
      triggerNotify("Pomodoro complete!");
      setAlarmOpen(true);
      setRunning(false);
    }
  }, [running, left]);

  const handleToggle = () => {
    if (!running && left === 0) {
      setLeft(total);
      setAlarmOpen(false);
      setRunning(true);
      return;
    }
    setRunning((prev) => !prev);
  };

  const handleTotalChange = (nextValue: string) => {
    const parsed = Number.parseInt(nextValue, 10);
    if (!Number.isFinite(parsed) || parsed < 1) return;
    setTotal(parsed);
    if (!running) {
      setLeft(parsed);
    }
  };

  const radius = 54;
  const circumference = 2 * Math.PI * radius;
  const strokeDashoffset = circumference * (1 - pct / 100);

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
        textAlign: "center",
      }}
    >
      <h1 style={{ margin: "0 0 16px", fontSize: 22, fontWeight: 700 }}>
        Pomodoro Focus Timer
      </h1>

      <div
        style={{
          display: "flex",
          flexDirection: "column",
          alignItems: "center",
          gap: 12,
          marginBottom: 16,
        }}
      >
        <svg width={140} height={140} viewBox="0 0 140 140" aria-label="Timer ring">
          <circle
            cx={70}
            cy={70}
            r={radius}
            fill="none"
            stroke="#E2E8F0"
            strokeWidth={10}
          />
          <circle
            cx={70}
            cy={70}
            r={radius}
            fill="none"
            stroke="#2563EB"
            strokeWidth={10}
            strokeDasharray={circumference}
            strokeDashoffset={strokeDashoffset}
            strokeLinecap="round"
            transform="rotate(-90 70 70)"
          />
          <text
            x="70"
            y="76"
            textAnchor="middle"
            fontSize="24"
            fontWeight="700"
            fill="#0F172A"
            data-testid="clock"
          >
            {formatTime(left)}
          </text>
        </svg>

        <div data-testid="pct" style={{ fontSize: 16, fontWeight: 600 }}>
          {pct}%
        </div>

        <div
          role="progressbar"
          aria-valuenow={pct}
          aria-valuemin={0}
          aria-valuemax={100}
          style={{
            width: "100%",
            height: 10,
            borderRadius: 999,
            background: "#E2E8F0",
            overflow: "hidden",
          }}
        >
          <div
            style={{
              width: `${pct}%`,
              height: "100%",
              background: "#2563EB",
              transition: "width 0.2s ease",
            }}
          />
        </div>
      </div>

      <div
        style={{
          display: "flex",
          justifyContent: "center",
          flexWrap: "wrap",
          gap: 10,
          marginBottom: 16,
        }}
      >
        <button
          data-testid="btn-start"
          type="button"
          onClick={handleToggle}
          style={{
            padding: "10px 20px",
            borderRadius: 8,
            border: "none",
            background: running ? "#F59E0B" : "#2563EB",
            color: "#FFFFFF",
            fontWeight: 600,
            cursor: "pointer",
          }}
        >
          {running ? "Pause" : "Start"}
        </button>
        <button
          data-testid="btn-reset"
          type="button"
          onClick={resetTimer}
          style={{
            padding: "10px 20px",
            borderRadius: 8,
            border: "1px solid #CBD5E1",
            background: "#FFFFFF",
            color: "#0F172A",
            fontWeight: 600,
            cursor: "pointer",
          }}
        >
          Reset
        </button>
      </div>

      <label
        style={{
          display: "inline-flex",
          alignItems: "center",
          gap: 8,
          fontSize: 14,
        }}
      >
        Duration (sec):
        <input
          data-testid="inp-total"
          type="number"
          min={1}
          value={total}
          onChange={(e) => handleTotalChange(e.target.value)}
          style={{
            width: 80,
            padding: "6px 8px",
            borderRadius: 6,
            border: "1px solid #CBD5E1",
          }}
        />
      </label>

      {alarmOpen && (
        <div
          data-testid="modal"
          role="dialog"
          aria-modal="true"
          style={{
            marginTop: 20,
            padding: 16,
            borderRadius: 10,
            border: "1px solid #BFDBFE",
            background: "#EFF6FF",
          }}
        >
          <p style={{ margin: "0 0 12px", fontWeight: 700 }}>
            Focus session complete!
          </p>
          <button
            type="button"
            onClick={resetTimer}
            style={{
              padding: "8px 16px",
              borderRadius: 6,
              border: "none",
              background: "#2563EB",
              color: "#FFFFFF",
              fontWeight: 600,
              cursor: "pointer",
            }}
          >
            Dismiss
          </button>
        </div>
      )}
    </main>
  );
}
