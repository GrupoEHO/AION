use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, SystemTime};

use aion_ast::{DiagnosticReport, NodeKind, Program, PropValue};
use aion_checker::check_program;
use aion_ext::ExtRegistry;
use aion_parser::parse_file_with_includes;
use aion_runtime_net::{build_router, generate_proto3, RuntimeConfig};
use aion_runtime_ui::{compute_layout, SignalStore, Viewport};
use axum::body::Body;
use axum::extract::{Path as AxumPath, Query, Request, State};
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use serde_json::json;
use tokio::sync::broadcast;
use tower::ServiceExt;

const WEB_SHELL_HTML: &str = r#"<!doctype html>
<html lang="es">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>AION Web Runtime · Hot Reload</title>
  <link rel="icon" type="image/png" href="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAIAAAAlC+aJAAAABGdBTUEAALGPC/xhBQAAACBjSFJNAAB6JgAAgIQAAPoAAACA6AAAdTAAAOpgAAA6mAAAF3CculE8AAAARGVYSWZNTQAqAAAACAABh2kABAAAAAEAAAAaAAAAAAADoAEAAwAAAAEAAQAAoAIABAAAAAEAAABAoAMABAAAAAEAAABAAAAAAEZRQrAAAAHNaVRYdFhNTDpjb20uYWRvYmUueG1wAAAAAAA8eDp4bXBtZXRhIHhtbG5zOng9ImFkb2JlOm5zOm1ldGEvIiB4OnhtcHRrPSJYTVAgQ29yZSA2LjAuMCI+CiAgIDxyZGY6UkRGIHhtbG5zOnJkZj0iaHR0cDovL3d3dy53My5vcmcvMTk5OS8wMi8yMi1yZGYtc3ludGF4LW5zIyI+CiAgICAgIDxyZGY6RGVzY3JpcHRpb24gcmRmOmFib3V0PSIiCiAgICAgICAgICAgIHhtbG5zOmV4aWY9Imh0dHA6Ly9ucy5hZG9iZS5jb20vZXhpZi8xLjAvIj4KICAgICAgICAgPGV4aWY6Q29sb3JTcGFjZT4xPC9leGlmOkNvbG9yU3BhY2U+CiAgICAgICAgIDxleGlmOlBpeGVsWERpbWVuc2lvbj4xMDI0PC9leGlmOlBpeGVsWERpbWVuc2lvbj4KICAgICAgICAgPGV4aWY6UGl4ZWxZRGltZW5zaW9uPjEwMjQ8L2V4aWY6UGl4ZWxZRGltZW5zaW9uPgogICAgICA8L3JkZjpEZXNjcmlwdGlvbj4KICAgPC9yZGY6UkRGPgo8L3g6eG1wbWV0YT4Kwe07qQAADY9JREFUaAXVWvtXE1ceJzOZSQghvAJIkAhSrGIVfB4f1VpXoa5Aa3mpZ9ftsfvjtj+u+4/0sf1tt63LY6vWtY9tQUBP67q2HhCrYMtDBcEgSgCFJJOZ/dzcyc3kSYB4evYeTGbuvd/v9/N93kfUbdq6M+nXa4qiQLhOp1syBP2SKRNCuBzoFAAXggOmWLo1QnjF9xpbXAw8dChIAdoVm2N8qOKdRSQqUU2GAKOQwtkxqAEFKG6EJInKsBaNESZSwjCKQEfsCQRjlMbpoF1kPIxCzQGKL8ZsKiVcN0oIduFDVAa1ULTRaP2gpYQyQxrlIeCBKBOW2w2IMVDG4B4nleqBBcVEs8SChKiR0IB8+CpmDMQhQ7E5s9HnXkZJIvrKPKuYi9UkRLGQ1+cbQl402avN0sSihzLP0QOyLBcUFCB6HoyM6DjVUvBDYnV4jh4A0JN/fPvEH054ZRnPCskChG6C2/PygMvlKt9Uvm3bdkWRS0tLe3t7RYPIkiFIE6qUNs4Wo6Pfs766ixf8RWRFh6JxBomWEPj0en1dfQPP41tsaDyKr4jVlBDqSI0Kb/FIDJ1DDROJWzj/WD0ej2f37t3btm7Fg9vt2bptG17xTGmCzA97RYQfi33QGHQgDW5Epceqjs+IJT9afxA5ZaXIJpPp6NFjHE/iE/A4jmtsbEwxmRRfMlASRuhFYkTSIR6JmKMq4Ge6fOsnIfr379+/5sUXmcklSSpZ++K+/fvnXS41DYLjNMQnfjBxfYcoEBdNjEkonVlZ1tr6BiwAbBpAw/R19fVZWVnoxysqEhtd5kOCFYDVq6urUf4ljQIwsOSRCgrs1TU1brd7OfYO1zaRCsC6+fkrq6pqWPBo5QH64aoqW36+JJFsJrGUgIANzQGtxEU/I9Zra2uzrFYEUjixGl21b2J3QUcTokHCPACrI3EPHDwIS4ejpz2oqRUHK9euXQtf0TSgOR1tfjz9CVMAwkitNJtlJWB+4EMNZTgUWTGbU48dO0Z6ArPY+FIeAtyXQu2ngdXLN23atWu31vyCIHz//XdXr/5HFEX/xCS3x71jx87y8nKX24VsjpHQSJB4ciQBCgCEKBqOH/+dIIoMEEw/Pzd/+pNPP/7b3589m6OhgoUS5ZMX9NhcCHqBTVbVC4Yc/MYsoD6AlpInQAFYfc/ePWVlZVrzGwzi5cuXBgZ++fnnO50dF/FKJUMqNhdlZeW797ysnU9GoZxmedA8qqC1X7AINcpyFcDuwJxqbmhs0Pobcf/kyZPWlmbs4fS8/uyZz6anp3helQUddJzu+PHjFouFWlGLjCji23XjIIe/kKHw1+Uq4EJhqagsLn4BNZRxR3h8/vnng0NDPLajgn54ePiLC18IguoEWE6SvC+UlFRUVGhXDMD2SjLP6/R63Keo2P3fjHfow7IUQGnPzsk+8matJJEjC+UN0A8ejF44f17AFtrX4IZzZ8+NjIywioQa6pHk2ob6nJxsumj4yBXrCqPNbmF1DJ3KQtVqWQrAfkeOHMnPt3m9AfMD7tlz5yYnH0ETqgBwP3z48MxnZzCEmOA4nUEUnc6pjosXfX6DlRVrrrFsa+6addZHD2fAjED3W4Qyifa59BMZZBcWFR367WEkJeMOiIODA+3ffqMtnRg1GAztbd9UVx0uKVkzMzvd1vZta3PrwMCgaNBnWU2rVqdnZBkRPEO/TM/OeFRHkfiHqxZIg6UrANfX19elpaW5XIGlF8Zsbm5xOp1AzLTCAzDNzs42NzXv3LWrtbW5r68P9s20GvML0nLyzIIAlN6ZaXnkrhNZoxYjEpILoMcMVQFMxB9IYhcvhgkVsHT9S6/s28/Mjy2yIAo9N3ouX+rUmp/FqFEUOzs7vm1rk2VvRqZp5ao0a46R43VeBSnN6Xlu+BenxyWjQFEplDDaek0BBxRgyOJ8QHxjR2A0Glkth+0RVKdPn3a7XFjXIvLBHZExmc+3Z9jsqQYDJ0vYW8BipNKMjTydeDjH0Eckj9ipeiB+24MLdgG7dr28bft2oCfXx76GS4eurs7u69dD0Mu+MEC8CaLOXmDJW2lONmENliUPOfEAu56s2fLQwGPfFZ5qfgxFsz0VxwAvOgdQHGD4o0cbEdbs2AUcCPGmpibKPfCJKigrvKDk2Uz5dkuKWY9XWjdVHOT+gn9w3zn/FL6QRFGIJ+4D/MPOxNqhyM+w+quv/gYJQNcgsr3RJYlGsf1iW39/H6oQIyOHAk7JzjOWbcldU5plMvNAz0bpA0rqk0n32Ohsekbaxg0bkQ0hExZ8ZTm24EwyAQjS09Pr6uu0VoQrJicnz5z5zIeeQAR0WfFmWoUNm62lG63mNAHz2S6bhDyqhe8uAhengz8/fvp0vqrq8J9P/SUtzaLlTEQu1BangNvteu3QoaLCIt8CpPLGtvns2bP37t7Tkw0mhyJjSefXl2W/VJ6bnmHAK4ImEgzsdLgHI7NPHs8VrlpVU/O63V5w+HCVdnMBKqptJHK1bxEKIOJttrw3jhzxaLY9ep6/f+/+l198CfNjPTZb9Gs3ZG3cnGfNSU7CXQRBzipeAAZgCYJ+Ztp9d2AK90ZvvXUyMyNrbm6upro6Ly+PpRYIIq7H2s5FKADbvPFmbU5OjlYAx3PNzf9ACCWb9KvXpG/cYl1hMyfxsoSYCQS8v7b4ehD3AOaccg/emX72zIXzzct797o8bskrZ2XnwECsNEfW3u8WMMNfvAogZoqLiysrKtnKBe4Intu3bl1sbzeI+nUbsu1FFoADDhLgAfTEjviHxvFJqPQz066+m4+7r41PPXatWJF78u2TxNCYo0OBdldUvlZSUsJCNIL7KC8fdKAPKOC3kn88+Bv2bGhoTLVok0yH4G5pbnHNufLyUyzponrdoIIhqOkfOCFvETbTTqmvd7LnB8fEuCtJ4STJXVS0urCwkLkUsWGxpDYexaFZhcM4aOFotVIVoF3RdEDwlJeV7X1ln9a52C9cu3btypUrKRaDfXUmM3NAEtFE4XQK3DLt9PTdfHTjx3HH2Jws090aDqJCd3f31av/1W494OE9e/fi0AyhWhMwtgw9HVUViKioSqMkYYN19Ngx7M9Y9sCcLtd8S3OTxyPl2symFB5oafPVDSIFuBEw007v7d7J3usOx5hLIdDJdTpmYhoaylpzcxNZ0X21Ff0QIQoCvE1245HLV8CxmB8IoWg6uObdO3ft3rxlKy4UKER84vze0d7e3dNtSTPkF2jjikzBTQpwzjjd/Tcf98LqD+YUbNIi2QoHg5s3ejo6LgY5weXevHnzjp07mMOZemAegjOgAJEc1lAIk03J2DbDMGh0nITE1FRrawvWJpvdjP2Zb8hnV45YfgaxfnOy98eJCUBHBPFkKGrT6VpbWqannTSw6DRIqm9oNOJGPuxHzhA+CyiAQDxYcWDtulJSFvwwELvffP3l3eG76ZnJuStSoCQsxHE4qnMz04A+4Yv1ZzJWqtjQfebEAjI8NPjvr7/CdlBFr0vyeKXSdesr/YdmYjy/+RahAJBlZ2cjHNWl1OcAhKbDMXH+/L/0Al9UnCEacG6EArC6p+/G5I1rDx0PcGPFw+whkmK86gUBh+aH4+Mk7n0NtoL0ujpyI4+HGLSxPADz17xes9Juxz6esYDBIGx0dDzTasrOS4bfYfXbvQ4UR8f4M3JjQliGBCqjjvzAc/zY2Ni5M2fxkxqbIXmllavsVdXVOGCwzvCHqAoAPa7CsfPBLy5wH00jWOjOnTsXLlxITtGvLsmYdbpv3XiEWHeMzZNY9x+mwsUs2IMk/urrr4YGB5kTQOJ2uQ8dOmTLs7F1LZxPkAJwHN5pFwxQW1ebmWGVJS85tSCiFfKL4j9bmp1TUyaTEXvg7h8c46NPsfL68s8XYeESYvZQieST45xTTmQzgg+C6DkJC5w1K/tIbR2KdQgbBjVIATZJ8nhKS9cfOHAQazvthAdSUlL6+/qufPddstEwO+Mauz+r4BqK9xdwRrzUB4NB6Orq6Ou/DUFqwVCSUEkrKivXry9lq7VaUv05zefZCiCRKoQHGryY9Kd33il+AXsSXJnocFqHWXp6ej766K+OiQmOoCZtqVCD6JjjwBChMjw8lJubiwsvvSCS9FUU/LyZmpZ66dJlLIwBSvJDG0EbUIAOItzxM8T27dt/f+KEJHtFQUQGY8vwwfvvf/LJxxMTE75TS4BPYp8QSA6Ho72t7dZPP6WYU202m9FgRDYW2Ffe+unW/Xs4cgSynIpWFcCL1hLvvvtuUWEhKK9fu/bee++dPv3p6MgIwgUtsYjDuZFSoNPdHxnp6uxExKZaUvNsK0ymlFRLWmdHJ3wQ4vmAApQXQCPx8UtjR2fnhx9+0NLUNDo6gm0zoIdQhstOWA+uKnDBy3Gjo6NdXV0IXU7H4RLkyZPH/f39IUYM8gjix2w248hy6tQp7BPBAnsVbHsShmwxjGAvGA4UN6BBdzd+f9iyZQvyG2Vda0pdyP/cBWhkElIeNtDOW4xosqNcMm0UQb7rO44DqpCFOcgDIMYwdECLwiiu7kSjh1ASVBReCIJlAQ3h9au8qgqghtK/aCBijwZKWBj9AoTR5S5ISEUFPACCGG0BdtGJYxPGGI0xpMUZUEDb+3/0/D+JYQiKj28ypAAAAABJRU5ErkJggg==" />
  <style>
    :root { color-scheme: dark; }
    * { box-sizing: border-box; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; scrollbar-width: thin; scrollbar-color: rgba(100,116,139,.35) transparent; }
    ::-webkit-scrollbar { width: 5px; height: 5px; }
    ::-webkit-scrollbar-track { background: transparent; }
    ::-webkit-scrollbar-thumb { background: rgba(100,116,139,.35); border-radius: 999px; }
    ::-webkit-scrollbar-thumb:hover { background: rgba(100,116,139,.55); }
    body { margin: 0; background: #0B1120; color: #E2E8F0; display: grid; grid-template-columns: 1fr 380px; min-height: 100vh; }
    @media (max-width: 960px) { body { grid-template-columns: 1fr; } }
    main { display: flex; flex-direction: column; align-items: center; padding: 20px; gap: 16px; }
    .toolbar { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; background: #1E293B; padding: 10px 16px; border-radius: 10px; }
    .toolbar button { background: #334155; color: #F8FAFC; border: 0; padding: 6px 12px; border-radius: 6px; cursor: pointer; font-weight: 600; font-size: 13px; }
    .toolbar button.active { background: #2563EB; }
    .toolbar button.reload { background: #0D9488; }
    .toolbar button.restart { background: #D97706; }
    .badge { font-size: 12px; color: #94A3B8; }
    #stage-wrap { position: relative; border: 2px solid #334155; border-radius: 14px; overflow: auto; max-width: 100%; box-shadow: 0 20px 50px rgba(0,0,0,.45); }
    #stage { position: relative; overflow: hidden; }
    #error-overlay { display: none; position: absolute; inset: 0; background: rgba(15, 23, 42, .94); color: #FCA5A5; padding: 18px; overflow: auto; z-index: 20; font-family: ui-monospace, monospace; font-size: 12px; }
    .aion-node { position: absolute; display: flex; align-items: center; }
    .aion-btn { border: 0; cursor: pointer; justify-content: center; transition: opacity .15s; }
    .aion-btn:hover { opacity: .9; }
    .aion-btn:focus-visible { outline: 2px solid var(--aion-focus-ring, #2563EB); outline-offset: 2px; }
    .aion-inp { border: 1px solid #CBD5E1; padding: 0 12px; color: #0F172A; font-size: 14px; outline: none; }
    .aion-inp { transition: border-color .18s ease, box-shadow .18s ease; }
    .aion-inp:focus { border-color: var(--aion-focus-border, #2563EB) !important; box-shadow: 0 0 0 2px color-mix(in srgb, var(--aion-focus-border, #2563EB) 22%, transparent); }
    .aion-inp-wrap { position: absolute; display: block; overflow: visible !important; }
    .aion-inp-wrap > .aion-inp { width: 100%; height: 100%; box-sizing: border-box; }
    .aion-inp-lbl { position: absolute; left: 10px; top: 50%; transform: translateY(-50%); padding: 0 4px; font-size: 14px; color: var(--aion-ph, #64748B); background: transparent; pointer-events: none; transition: top .16s ease, transform .16s ease, font-size .16s ease, color .16s ease, background .16s ease; white-space: nowrap; }
    .aion-inp-wrap.aion-multiline > .aion-inp-lbl { top: 14px; transform: none; }
    .aion-inp-wrap > .aion-inp:focus + .aion-inp-lbl, .aion-inp-wrap > .aion-inp:not(:placeholder-shown) + .aion-inp-lbl { top: 0; transform: translateY(-50%); font-size: 11px; font-weight: 600; background: var(--aion-inp-bg, #FFFFFF); }
    .aion-inp-wrap > .aion-inp:focus + .aion-inp-lbl { color: var(--aion-focus-border, #2563EB); }
    .aion-sel { border: 1px solid #CBD5E1; padding: 0 10px; color: #0F172A; font-size: 14px; outline: none; cursor: pointer; }
    .aion-txt { white-space: nowrap; pointer-events: none; }
    aside { background: #111827; border-left: 1px solid #1F2937; padding: 16px; overflow: auto; display: flex; flex-direction: column; gap: 14px; }
    h3 { margin: 0 0 6px; font-size: 13px; text-transform: uppercase; letter-spacing: .06em; color: #94A3B8; }
    pre { margin: 0; background: #0B1120; border: 1px solid #1F2937; border-radius: 8px; padding: 10px; font-size: 12px; overflow: auto; max-height: 220px; color: #CBD5E1; }
    #toast { position: fixed; bottom: 20px; left: 50%; transform: translateX(-50%); background: #0F172A; color: #F8FAFC; border: 1px solid #334155; padding: 10px 18px; border-radius: 8px; display: none; font-size: 14px; z-index: 99; }
  </style>
</head>
<body>
  <main>
    <div class="toolbar">
      <strong style="font-size:14px;">AION Web</strong>
      <button id="btn-mobile" class="active" onclick="loadViewport('mobile', false)">Mobile 390×844</button>
      <button id="btn-desktop" onclick="loadViewport('desktop', false)">Desktop 1440×900</button>
      <button class="reload" onclick="triggerHotReload()" title="Preserva estado #S (tecla r)">⚡ Hot Reload</button>
      <button class="restart" onclick="triggerHotRestart()" title="Reinicia estado #S (tecla R)">🔄 Hot Restart</button>
      <button style="background:#DC2626;" onclick="triggerShutdown()" title="Detener servidor web">⏹ Detener</button>
      <span id="status-badge" class="badge">Cargando...</span>
    </div>
    <div id="stage-wrap">
      <div id="stage"></div>
      <pre id="error-overlay"></pre>
    </div>
  </main>
  <aside>
    <div>
      <h3>Signals (#S) en vivo</h3>
      <pre id="signals-view">{}</pre>
    </div>
    <div>
      <h3>Última respuesta #API</h3>
      <pre id="api-view">Sin llamadas aún</pre>
    </div>
    <div>
      <h3>Esquema .proto generado (#M)</h3>
      <pre id="proto-view"></pre>
    </div>
  </aside>
  <div id="toast"></div>

  <script>
    let bundle = null;
    let signals = {};
    let signalTypes = {};
    let persistedSet = new Set();
    let dirtyPersistedSet = new Set();
    let persistTimer = null;
    const selOptionsCache = new Map();
    let sensitiveSet = new Set();
    let activeScreens = {};
    let didInitRoot = false;
    let currentViewport = 'mobile';
    const STORAGE_PREFIX = 'aion_state:' + (location.pathname || 'root') + ':';

    function syncPersistedSignals(loadFromStorage, clearStorage) {
      persistedSet.clear();
      sensitiveSet.clear();
      signalTypes = {};
      for (const n of bundle.program.nodes) {
        if (n.kind?.node_type === 'signal') {
          signalTypes[n.id] = n.kind.ty;
          const isSensitive = Boolean(n.kind.sensitive);
          const isPersisted = Boolean(n.kind.persist) && !isSensitive;
          if (isSensitive) sensitiveSet.add(n.id);
          if (isPersisted) persistedSet.add(n.id);
          if (clearStorage) {
            try { localStorage.removeItem(STORAGE_PREFIX + n.id); } catch (_) {}
          } else if (loadFromStorage && isPersisted) {
            try {
              const raw = localStorage.getItem(STORAGE_PREFIX + n.id);
              if (raw !== null) signals[n.id] = JSON.parse(raw);
            } catch (_) {}
          }
        }
      }
    }

    function markDirtyPersist(sigId) {
      if (sigId && persistedSet.has(sigId)) dirtyPersistedSet.add(sigId);
    }

    function flushPersistedSignals() {
      if (persistTimer) {
        clearTimeout(persistTimer);
        persistTimer = null;
      }
      if (dirtyPersistedSet.size === 0) return;
      for (const id of dirtyPersistedSet) {
        try {
          localStorage.setItem(STORAGE_PREFIX + id, JSON.stringify(signals[id]));
        } catch (_) {}
      }
      dirtyPersistedSet.clear();
    }

    function scheduleSavePersistedSignals() {
      if (dirtyPersistedSet.size === 0 || persistTimer) return;
      persistTimer = setTimeout(() => {
        persistTimer = null;
        flushPersistedSignals();
      }, 150);
    }

    function savePersistedSignals() {
      scheduleSavePersistedSignals();
    }

    if (typeof window !== 'undefined' && typeof window.addEventListener === 'function') {
      window.addEventListener('pagehide', flushPersistedSignals);
    }
    if (typeof document !== 'undefined' && typeof document.addEventListener === 'function') {
      document.addEventListener('visibilitychange', () => {
        if (document.visibilityState === 'hidden') flushPersistedSignals();
      });
    }

    function coerceSignalValue(sigId, rawVal) {
      const ty = signalTypes[sigId];
      if (ty === 'I32') {
        if (typeof rawVal === 'number') return Math.round(rawVal);
        const n = parseInt(rawVal, 10);
        return Number.isNaN(n) ? 0 : n;
      }
      if (ty === 'F64') {
        if (typeof rawVal === 'number') return rawVal;
        const n = parseFloat(rawVal);
        return Number.isNaN(n) ? 0 : n;
      }
      if (ty === 'Bool') return truthy(rawVal);
      if (ty === 'Str') return String(rawVal ?? '');
      return rawVal;
    }

    function extractSelectOptions(ui) {
      const optSig = getUiArg(ui, 'options', null);
      if (optSig && Array.isArray(signals[optSig])) {
        const srcArr = signals[optSig];
        const valField = getUiArg(ui, 'value_field', null);
        const lblField = getUiArg(ui, 'label_field', null);
        const cacheKey = `${optSig}|${valField || ''}|${lblField || ''}`;
        const cached = selOptionsCache.get(cacheKey);
        if (cached && cached.ref === srcArr && cached.len === srcArr.length) {
          return cached.opts;
        }
        const opts = srcArr.map(entry => {
          if (entry && typeof entry === 'object') {
            const vf = valField || ('id' in entry ? 'id' : ('value' in entry ? 'value' : Object.keys(entry)[0]));
            const lf = lblField || ('name' in entry ? 'name' : ('label' in entry ? 'label' : vf));
            const v = entry[vf] ?? '';
            const l = entry[lf] ?? v;
            return { value: String(v), label: String(l) };
          }
          const s = String(entry ?? '');
          const bar = s.indexOf('|');
          return bar >= 0 ? { value: s.slice(0, bar), label: s.slice(bar + 1) } : { value: s, label: s };
        });
        selOptionsCache.set(cacheKey, { ref: srcArr, len: srcArr.length, opts });
        return opts;
      }
      let raw = [];
      if (ui.body?.body_kind === 'options') raw = ui.body.value || [];
      else if (ui.body?.body_kind === 'text' && ui.body.value?.template) {
        raw = ui.body.value.template.split(',').map(s => s.trim()).filter(Boolean);
      } else if (ui.args?.[5]?.arg_kind === 'node_ref') {
        const arr = signals[ui.args[5].value];
        if (Array.isArray(arr)) raw = arr.map(x => String(x));
      }
      return raw.map(entry => {
        const s = String(entry);
        const bar = s.indexOf('|');
        return bar >= 0 ? { value: s.slice(0, bar), label: s.slice(bar + 1) } : { value: s, label: s };
      });
    }

    function getUiArg(ui, name, posIndex) {
      const args = ui?.args || [];
      if (name) {
        const named = args.find(a => a?.arg_kind === 'named' && a.value?.key === name);
        if (named) return named.value?.value?.value;
      }
      if (posIndex !== undefined && posIndex !== null) {
        let pi = 0;
        for (const a of args) {
          if (a?.arg_kind === 'named') continue;
          if (pi === posIndex) return a?.value;
          pi++;
        }
      }
      return undefined;
    }

    function hasUiFlag(ui, name) {
      const args = ui?.args || [];
      for (const a of args) {
        if (a?.arg_kind === 'ident' && a.value === name) return true;
        if (a?.arg_kind === 'named' && a.value?.key === name) {
          const inner = a.value?.value;
          if (!inner) return true;
          if (inner.arg_kind === 'bool') return Boolean(inner.value);
          if (inner.arg_kind === 'ident') return inner.value === 'true' || inner.value === 'on';
          if (inner.arg_kind === 'int') return inner.value !== 0;
          return true;
        }
      }
      return false;
    }

    function applyBorderStyle(el, borderVal) {
      const resolved = resolveColor(borderVal, null);
      if (!resolved) return;
      const s = String(resolved).trim();
      if (!s) return;
      el.style.border = s.startsWith('#') || s.startsWith('rgb') ? ('1px solid ' + s) : s;
      el.style.boxSizing = 'border-box';
    }

    function applyShadowStyle(el, shadowVal) {
      if (!shadowVal) return;
      const s = String(shadowVal).trim().toLowerCase();
      if (s === 'none') el.style.boxShadow = 'none';
      else if (s === 'sm') el.style.boxShadow = '0 1px 3px rgba(15,23,42,.12), 0 1px 2px rgba(15,23,42,.06)';
      else if (s === 'md') el.style.boxShadow = '0 4px 12px rgba(15,23,42,.12), 0 2px 4px rgba(15,23,42,.08)';
      else if (s === 'lg') el.style.boxShadow = '0 12px 28px rgba(15,23,42,.18), 0 4px 10px rgba(15,23,42,.08)';
    }

    function resolveThemeTokenColor(tokenName) {
      if (!tokenName) return null;
      const dynVal = signals['#C___theme_' + tokenName];
      if (typeof dynVal === 'string' && dynVal.trim()) return dynVal.trim();
      const themeNode = (bundle?.program?.nodes || []).find(n => n.kind?.node_type === 'theme')?.kind;
      if (!themeNode || !Array.isArray(themeNode.tokens)) return null;
      const tok = themeNode.tokens.find(t => t.name === tokenName);
      if (!tok) return null;
      if (themeNode.mode_signal && tok.dark && truthy(signals[themeNode.mode_signal])) {
        return tok.dark;
      }
      return tok.light || null;
    }

    function resolveColor(val, fallback) {
      if (typeof val === 'string' && (val.startsWith('#S') || val.startsWith('#C'))) {
        const resolved = signals[val];
        return (typeof resolved === 'string' && resolved.trim()) ? resolved.trim() : fallback;
      }
      return (val !== undefined && val !== null && val !== '') ? val : fallback;
    }

    function applyTxtStyle(el, ui) {
      const isWrap = hasUiFlag(ui, 'wrap');
      const isEllipsis = hasUiFlag(ui, 'ellipsis');
      if (isWrap) {
        el.style.whiteSpace = 'normal';
        el.style.wordBreak = 'break-word';
        el.style.lineHeight = '1.3';
        el.style.alignItems = 'flex-start';
      } else if (isEllipsis) {
        el.style.display = 'block';
        el.style.whiteSpace = 'nowrap';
        el.style.overflow = 'hidden';
        el.style.textOverflow = 'ellipsis';
      }
    }

    function initRouters() {
      for (const n of bundle.program.nodes) {
        const ui = n.kind;
        if (ui?.node_type === 'ui' && ui.widget === 'ROUTER') {
          const children = ui.body?.body_kind === 'children' ? ui.body.value : [];
          const initial = getUiArg(ui, 'initial', 0) || children[0];
          if (initial && !(n.id in activeScreens)) activeScreens[n.id] = initial;
        }
      }
    }

    function getDynamicListSig(ui) {
      if (!ui || ui.widget !== 'LIST') return null;
      const named = (ui.args || []).find(a => a?.arg_kind === 'named' && a.value?.key === 'bind' && a.value?.value?.arg_kind === 'node_ref');
      if (named) return named.value.value.value;
      const ref = (ui.args || []).find(a => a?.arg_kind === 'node_ref');
      return ref ? ref.value : null;
    }

    function isInsideDynamicListTemplate(id, nodeMap, parentMap) {
      let cur = id;
      while (cur) {
        const p = parentMap[cur];
        if (!p) break;
        const pUi = nodeMap[p];
        if (getDynamicListSig(pUi)) return true;
        cur = p;
      }
      return false;
    }

    function evalUiVisible(ui, itemCtx) {
      if (!ui) return true;
      const rawNamed = (ui.args || []).find(a => a?.arg_kind === 'named' && a.value?.key === 'visible')?.value?.value;
      if (!rawNamed) return true;
      if (rawNamed.arg_kind === 'expr') {
        return truthy(evalExpr(rawNamed.value, null, itemCtx));
      }
      const v = rawNamed.value;
      if (rawNamed.arg_kind === 'node_ref' || (typeof v === 'string' && (v.startsWith('#S') || v.startsWith('#C')))) {
        return truthy(sigVal(v));
      }
      return truthy(v);
    }

    function isNodeVisible(id, nodeMap, parentMap) {
      if (isInsideDynamicListTemplate(id, nodeMap, parentMap)) return false;
      let mc = id;
      while (mc) {
        const mu = nodeMap[mc];
        if (mu?.widget === 'MODAL' && !truthy(sigVal(getUiArg(mu, 'open', 0)))) return false;
        if (!evalUiVisible(mu, null)) return false;
        mc = parentMap[mc];
      }
      let cur = id;
      while (cur) {
        const p = parentMap[cur];
        if (!p) break;
        const pUi = nodeMap[p];
        if (pUi?.widget === 'ROUTER' && activeScreens[p] && activeScreens[p] !== cur) {
          return false;
        }
        cur = p;
      }
      return true;
    }

    function navigateTo(targetId) {
      for (const n of bundle.program.nodes) {
        const ui = n.kind;
        if (ui?.node_type === 'ui' && ui.widget === 'ROUTER') {
          const children = ui.body?.body_kind === 'children' ? ui.body.value : [];
          if (children.includes(targetId)) {
            activeScreens[n.id] = targetId;
            renderStage();
            const screenUi = bundle.program.nodes.find(x => x.id === targetId)?.kind;
            if (screenUi) runNodeEvent(screenUi, 'init', null);
            return true;
          }
        }
      }
      return false;
    }

    function showToast(msg) {
      const el = document.getElementById('toast');
      el.textContent = msg;
      el.style.display = 'block';
      clearTimeout(window._toastTimer);
      window._toastTimer = setTimeout(() => el.style.display = 'none', 2600);
    }

    function showErrorOverlay(report) {
      const ov = document.getElementById('error-overlay');
      if (!report) {
        ov.style.display = 'none';
        ov.textContent = '';
      } else {
        ov.style.display = 'block';
        ov.textContent = 'AION Check Error (guarda un .aion válido para Hot Reload):\n\n' + JSON.stringify(report, null, 2);
      }
    }

    function splitTplArgs(s) {
      const out = [];
      let cur = '', quote = null, depth = 0;
      for (let i = 0; i < s.length; i++) {
        const ch = s[i];
        if (quote) { cur += ch; if (ch === quote) quote = null; continue; }
        if (ch === '"' || ch === "'") { quote = ch; cur += ch; continue; }
        if (ch === '(') { depth++; cur += ch; continue; }
        if (ch === ')') { depth = Math.max(0, depth - 1); cur += ch; continue; }
        if (ch === ',' && depth === 0) { out.push(cur.trim()); cur = ''; continue; }
        cur += ch;
      }
      if (cur.trim()) out.push(cur.trim());
      return out;
    }

    function evalTplVal(expr, itemCtx) {
      const qIdx = expr.indexOf('??');
      if (qIdx !== -1) {
        const lhs = evalTplVal(expr.slice(0, qIdx).trim(), itemCtx);
        if (lhs === undefined || lhs === null) return evalTplVal(expr.slice(qIdx + 2).trim(), itemCtx);
        return lhs;
      }
      if ((expr.startsWith('"') && expr.endsWith('"')) || (expr.startsWith("'") && expr.endsWith("'"))) return expr.slice(1, -1);
      if (expr === 'true') return true;
      if (expr === 'false') return false;
      if (expr === 'null') return null;
      if (/^-?\d+(\.\d+)?$/.test(expr)) return Number(expr);
      if (expr === 'index') return itemCtx?.index;
      if (expr === 'item') return itemCtx?.item;
      if (expr.startsWith('item.')) {
        if (!itemCtx || itemCtx.item === undefined) return undefined;
        let cur = itemCtx.item;
        for (const p of expr.slice(5).split('.')) {
          if (cur && typeof cur === 'object' && p in cur) cur = cur[p];
          else return null;
        }
        return cur;
      }
      if (expr.startsWith('#')) {
        const dot = expr.indexOf('.');
        const sigId = dot === -1 ? expr : expr.slice(0, dot);
        if (!(sigId in signals)) return undefined;
        let cur = signals[sigId];
        if (dot !== -1) {
          for (const p of expr.slice(dot + 1).split('.')) {
            if (cur && typeof cur === 'object' && p in cur) cur = cur[p];
            else return null;
          }
        }
        return cur;
      }
      if (itemCtx?.locals && Object.prototype.hasOwnProperty.call(itemCtx.locals, expr)) return itemCtx.locals[expr];
      return undefined;
    }

    function resolveText(tpl, itemCtx) {
      if (typeof computedGraph !== 'undefined' && computedGraph.dirty.size > 0 && String(tpl ?? '').includes('#C')) {
        recomputeComputedSignals();
      }
      return String(tpl ?? '').replace(/\{([^{}]+)\}/g, (m, raw) => {
        const expr = raw.trim();
        const fnMatch = /^([A-Z_][A-Z0-9_]*)\((.*)\)$/.exec(expr);
        if (fnMatch) {
          const fn = fnMatch[1];
          const args = splitTplArgs(fnMatch[2]).map(a => evalTplVal(a, itemCtx));
          if (fn === 'FMT_MONEY') return aionFmtMoney(args[0] ?? 0, args[1]);
          if (fn === 'FMT_TIME') return aionFmtTime(args[0] ?? 0);
          if (fn === 'FMT_DATE') return aionFmtDate(args[0] ?? '', args[1]);
          if (fn === 'ROUND') { const n = Number(args[0] ?? 0) || 0, d = Math.max(0, Math.trunc(Number(args[1] ?? 0) || 0)), f = Math.pow(10, d); return String(Math.round(n * f) / f); }
          if (fn === 'ABS') return String(Math.abs(Number(args[0] ?? 0) || 0));
          if (fn === 'FLOOR') return String(Math.floor(Number(args[0] ?? 0) || 0));
          if (fn === 'CEIL') return String(Math.ceil(Number(args[0] ?? 0) || 0));
          if (fn === 'UPPER') return String(args[0] ?? '').toUpperCase();
          if (fn === 'LOWER') return String(args[0] ?? '').toLowerCase();
          if (fn === 'TRIM') return String(args[0] ?? '').trim();
          if (fn === 'TO_STR') return String(args[0] ?? '');
        }
        const val = evalTplVal(expr, itemCtx);
        if (val === undefined) return m;
        if (val === null) return '';
        return (typeof val === 'object') ? JSON.stringify(val) : String(val);
      });
    }

    function evalExpr(expr, resObj, itemCtx) {
      if (!expr || !expr.kind) return null;
      const k = expr.kind.expr_kind;
      const v = expr.kind.value;
      if (k === 'int' || k === 'float' || k === 'str' || k === 'bool') return v;
      if (k === 'node_ref') {
        if (typeof ensureComputedFresh === 'function') ensureComputedFresh(v);
        return signals[v];
      }
      if (k === 'ident') {
        if (itemCtx?.locals && Object.prototype.hasOwnProperty.call(itemCtx.locals, v)) return itemCtx.locals[v];
        if (v === 'res') return resObj;
        if (v === 'item') return itemCtx?.item;
        if (v === 'index') return itemCtx?.index;
        if (v === 'cur') return itemCtx?.cur;
        if (v === 'err') return itemCtx?.err;
        return null;
      }
      if (k === 'member') {
        const obj = evalExpr(v.object, resObj, itemCtx);
        return obj && typeof obj === 'object' ? obj[v.field] : null;
      }
      if (k === 'object') {
        const obj = {};
        for (const [key, valExpr] of v) obj[key] = evalExpr(valExpr, resObj, itemCtx);
        return obj;
      }
      if (k === 'list') {
        return (v || []).map(x => evalExpr(x, resObj, itemCtx));
      }
      if (k === 'call') {
        const cn = v.callee?.kind?.value;
        const evArgs = (v.args || []).map(a => evalExpr(a, resObj, itemCtx));
        if (cn === 'LIST_PUSH') return [...(Array.isArray(evArgs[0]) ? evArgs[0] : []), evArgs[1]];
        if (cn === 'UID') return 'id' + Date.now().toString(36) + Math.random().toString(36).slice(2, 8);
        if (cn === 'NOW') return Date.now();
        if (cn === 'FMT_TIME') return aionFmtTime(evArgs[0]);
        if (cn === 'FMT_MONEY') return aionFmtMoney(evArgs[0], evArgs[1]);
        if (cn === 'FMT_DATE') return aionFmtDate(evArgs[0], evArgs[1]);
        if (cn === 'SUM') return aionSum(evArgs[0], evArgs[1]);
        if (cn === 'SUM_WHERE') {
          const arr = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          const sf = String(evArgs[1] ?? '');
          const wf = String(evArgs[2] ?? '');
          const mv = evArgs[3];
          return arr.reduce((acc, el) => (el && typeof el === 'object' && el[wf] == mv) ? acc + (Number(el[sf]) || 0) : acc, 0);
        }
        if (cn === 'COUNT') return Array.isArray(evArgs[0]) ? evArgs[0].length : 0;
        if (cn === 'COUNT_WHERE') {
          const arr = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          const wf = String(evArgs[1] ?? '');
          const mv = evArgs[2];
          return arr.filter(el => el && typeof el === 'object' && el[wf] == mv).length;
        }
        if (cn === 'MIN') return Math.min(Number(evArgs[0]) || 0, Number(evArgs[1]) || 0);
        if (cn === 'MAX') return Math.max(Number(evArgs[0]) || 0, Number(evArgs[1]) || 0);
        if (cn === 'CLAMP') {
          const val = Number(evArgs[0]) || 0;
          const lo = Number(evArgs[1]) || 0;
          const hi = Number(evArgs[2]) || 0;
          return Math.min(Math.max(val, Math.min(lo, hi)), Math.max(lo, hi));
        }
        if (cn === 'MAP_GET') {
          const obj = evArgs[0];
          const key = String(evArgs[1] ?? '');
          const def = evArgs.length > 2 ? evArgs[2] : null;
          return (obj && typeof obj === 'object' && Object.prototype.hasOwnProperty.call(obj, key)) ? obj[key] : def;
        }
        if (cn === 'FILTER') {
          const arr = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          const wf = String(evArgs[1] ?? '');
          const mv = evArgs[2];
          return arr.filter(el => el && typeof el === 'object' && el[wf] == mv);
        }
        if (cn === 'FIND') {
          const arr = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          const wf = String(evArgs[1] ?? '');
          const mv = evArgs[2];
          const found = arr.find(el => el && typeof el === 'object' && el[wf] == mv);
          return found !== undefined ? found : null;
        }
        if (cn === 'AT') {
          const arr = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          const idx = Math.trunc(Number(evArgs[1] ?? -1));
          return (idx >= 0 && idx < arr.length) ? arr[idx] : null;
        }
        if (cn === 'FILTER_CONTAINS') {
          const arr = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          const fld = String(evArgs[1] ?? '');
          const q = String(evArgs[2] ?? '').trim().toLowerCase();
          if (!q) return [...arr];
          return arr.filter(el => {
            const val = (el && typeof el === 'object') ? el[fld] : el;
            return String(val ?? '').toLowerCase().includes(q);
          });
        }
        if (cn === 'SORT_BY') {
          const arr = Array.isArray(evArgs[0]) ? [...evArgs[0]] : [];
          const fld = String(evArgs[1] ?? '');
          const desc = String(evArgs[2] ?? 'asc').toLowerCase() === 'desc';
          arr.sort((a, b) => {
            const av = (a && typeof a === 'object') ? a[fld] : a;
            const bv = (b && typeof b === 'object') ? b[fld] : b;
            const an = Number(av), bn = Number(bv);
            let cmp = (!Number.isNaN(an) && !Number.isNaN(bn) && av !== '' && bv !== '')
              ? (an - bn)
              : String(av ?? '').localeCompare(String(bv ?? ''));
            return desc ? -cmp : cmp;
          });
          return arr;
        }
        if (cn === 'ABS') return Math.abs(Number(evArgs[0]) || 0);
        if (cn === 'FLOOR') return Math.floor(Number(evArgs[0]) || 0);
        if (cn === 'CEIL') return Math.ceil(Number(evArgs[0]) || 0);
        if (cn === 'SQRT') return Math.sqrt(Number(evArgs[0]) || 0);
        if (cn === 'POW') return Math.pow(Number(evArgs[0]) || 0, Number(evArgs[1]) || 0);
        if (cn === 'HYPOT') return Math.hypot(Number(evArgs[0]) || 0, Number(evArgs[1]) || 0);
        if (cn === 'SIN') return Math.sin(Number(evArgs[0]) || 0);
        if (cn === 'COS') return Math.cos(Number(evArgs[0]) || 0);
        if (cn === 'TAN') return Math.tan(Number(evArgs[0]) || 0);
        if (cn === 'ASIN') return Math.asin(Number(evArgs[0]) || 0);
        if (cn === 'ACOS') return Math.acos(Number(evArgs[0]) || 0);
        if (cn === 'ATAN') return Math.atan(Number(evArgs[0]) || 0);
        if (cn === 'ATAN2') return Math.atan2(Number(evArgs[0]) || 0, Number(evArgs[1]) || 0);
        if (cn === 'LN') return Math.log(Number(evArgs[0]) || 0);
        if (cn === 'LOG10') return Math.log10(Number(evArgs[0]) || 0);
        if (cn === 'EXP') return Math.exp(Number(evArgs[0]) || 0);
        if (cn === 'LERP') { const a = Number(evArgs[0]) || 0, b = Number(evArgs[1]) || 0, t = Number(evArgs[2]) || 0; return a + (b - a) * t; }
        if (cn === 'SIGN') return Math.sign(Number(evArgs[0]) || 0);
        if (cn === 'RAD') return (Number(evArgs[0]) || 0) * Math.PI / 180;
        if (cn === 'DEG') return (Number(evArgs[0]) || 0) * 180 / Math.PI;
        if (cn === 'PI') return Math.PI;
        if (cn === 'AVG') {
          const list = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          if (!list.length) return 0;
          const fld = evArgs[1];
          let tot = 0;
          for (const it of list) tot += Number((fld && it && typeof it === 'object') ? it[fld] : it) || 0;
          return tot / list.length;
        }
        if (cn === 'DATE_PARSE') {
          const raw = String(evArgs[0] ?? '').trim();
          if (!raw) return 0;
          if (/^-?\d+$/.test(raw)) return Number(raw);
          const ms = Date.parse(raw.includes('T') || raw.includes(' ') ? (raw.endsWith('Z') ? raw : raw + 'Z') : raw + 'T00:00:00Z');
          return Number.isNaN(ms) ? 0 : ms;
        }
        if (cn === 'DATE_ADD') {
          const ts = Number(evArgs[0]) || 0, amt = Math.trunc(Number(evArgs[1]) || 0), u = String(evArgs[2] ?? 'days').toLowerCase();
          if (u.startsWith('ms')) return ts + amt;
          if (u.startsWith('s')) return ts + amt * 1000;
          if (u === 'm' || u.startsWith('min')) return ts + amt * 60000;
          if (u.startsWith('h')) return ts + amt * 3600000;
          if (u.startsWith('d')) return ts + amt * 86400000;
          if (u.startsWith('w')) return ts + amt * 604800000;
          const d = new Date(ts);
          if (u.startsWith('mo')) d.setUTCMonth(d.getUTCMonth() + amt);
          else if (u.startsWith('y')) d.setUTCFullYear(d.getUTCFullYear() + amt);
          return d.getTime();
        }
        if (cn === 'DATE_DIFF') {
          const diff = (Number(evArgs[0]) || 0) - (Number(evArgs[1]) || 0), u = String(evArgs[2] ?? 'days').toLowerCase();
          if (u.startsWith('ms')) return diff;
          if (u.startsWith('s')) return diff / 1000;
          if (u === 'm' || u.startsWith('min')) return diff / 60000;
          if (u.startsWith('h')) return diff / 3600000;
          if (u.startsWith('w')) return diff / 604800000;
          return diff / 86400000;
        }
        if (cn === 'DATE_PARTS') {
          const d = new Date(Number(evArgs[0]) || 0);
          return { year: d.getUTCFullYear(), month: d.getUTCMonth() + 1, day: d.getUTCDate(), hour: d.getUTCHours(), minute: d.getUTCMinutes(), second: d.getUTCSeconds(), weekday: d.getUTCDay() };
        }
        if (cn === 'SLICE') {
          const list = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          const s = Math.trunc(Number(evArgs[1]) || 0);
          return evArgs.length > 2 ? list.slice(s, Math.trunc(Number(evArgs[2]) || 0)) : list.slice(s);
        }
        if (cn === 'REVERSE') return Array.isArray(evArgs[0]) ? [...evArgs[0]].reverse() : [];
        if (cn === 'UNIQUE') {
          const list = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          const fld = evArgs[1];
          const seen = new Set(), out = [];
          for (const it of list) {
            const k = String((fld && it && typeof it === 'object') ? it[fld] : it);
            if (!seen.has(k)) { seen.add(k); out.push(it); }
          }
          return out;
        }
        if (cn === 'PLUCK') {
          const list = Array.isArray(evArgs[0]) ? evArgs[0] : [], fld = String(evArgs[1] ?? '');
          return list.map(it => (it && typeof it === 'object') ? it[fld] : null);
        }
        if (cn === 'GROUP_BY') {
          const list = Array.isArray(evArgs[0]) ? evArgs[0] : [], fld = String(evArgs[1] ?? ''), out = {};
          for (const it of list) {
            const k = String((it && typeof it === 'object') ? (it[fld] ?? '') : it);
            if (!out[k]) out[k] = [];
            out[k].push(it);
          }
          return out;
        }
        if (cn === 'KEYS') return (evArgs[0] && typeof evArgs[0] === 'object' && !Array.isArray(evArgs[0])) ? Object.keys(evArgs[0]) : [];
        if (cn === 'MERGE') return Object.assign({}, (evArgs[0] && typeof evArgs[0] === 'object') ? evArgs[0] : {}, (evArgs[1] && typeof evArgs[1] === 'object') ? evArgs[1] : {});
        if (cn === 'STARTS_WITH') return String(evArgs[0] ?? '').startsWith(String(evArgs[1] ?? ''));
        if (cn === 'ENDS_WITH') return String(evArgs[0] ?? '').endsWith(String(evArgs[1] ?? ''));
        if (cn === 'SUBSTR') {
          const chars = Array.from(String(evArgs[0] ?? ''));
          let s = Math.trunc(Number(evArgs[1]) || 0);
          if (s < 0) s = Math.max(0, chars.length + s);
          const len = evArgs.length > 2 ? Math.max(0, Math.trunc(Number(evArgs[2]) || 0)) : (chars.length - s);
          return chars.slice(s, s + len).join('');
        }
        if (cn === 'PAD_LEFT') return String(evArgs[0] ?? '').padStart(Math.max(0, Math.trunc(Number(evArgs[1]) || 0)), String(evArgs[2] ?? ' ')[0] || ' ');
        if (cn === 'PAD_RIGHT') return String(evArgs[0] ?? '').padEnd(Math.max(0, Math.trunc(Number(evArgs[1]) || 0)), String(evArgs[2] ?? ' ')[0] || ' ');
        if (cn === 'URL_ENCODE') return encodeURIComponent(String(evArgs[0] ?? ''));
        if (cn === 'URL_DECODE') { try { return decodeURIComponent(String(evArgs[0] ?? '').replace(/\+/g, ' ')); } catch { return String(evArgs[0] ?? ''); } }
        if (cn === 'BASE64_ENCODE') { try { return btoa(unescape(encodeURIComponent(String(evArgs[0] ?? '')))); } catch { return ''; } }
        if (cn === 'BASE64_DECODE') { try { return decodeURIComponent(escape(atob(String(evArgs[0] ?? '').trim()))); } catch { return ''; } }
        if (cn === 'CSV_PARSE') {
          const txt = String(evArgs[0] ?? '');
          const rows = []; let row = [], cur = '', inQ = false;
          for (let i = 0; i < txt.length; i++) {
            const c = txt[i];
            if (inQ) {
              if (c === '"' && txt[i + 1] === '"') { cur += '"'; i++; }
              else if (c === '"') inQ = false;
              else cur += c;
            } else if (c === '"') inQ = true;
            else if (c === ',') { row.push(cur); cur = ''; }
            else if (c === '\r' || c === '\n') {
              if (c === '\r' && txt[i + 1] === '\n') i++;
              row.push(cur); cur = ''; rows.push(row); row = [];
            } else cur += c;
          }
          if (cur.length || row.length) { row.push(cur); rows.push(row); }
          if (rows.length < 2) return [];
          const hdr = rows[0].map(h => h.trim());
          return rows.slice(1).filter(r => !(r.length === 1 && r[0] === '')).map(r => {
            const o = {}; hdr.forEach((h, idx) => o[h] = r[idx] ?? ''); return o;
          });
        }
        if (cn === 'CSV_STRINGIFY') {
          const arr = Array.isArray(evArgs[0]) ? evArgs[0] : [];
          if (!arr.length) return '';
          const hdr = [];
          for (const r of arr) if (r && typeof r === 'object') for (const k of Object.keys(r)) if (!hdr.includes(k)) hdr.push(k);
          const esc = (v) => { const s = String(v ?? ''); return /[,"\n\r]/.test(s) ? '"' + s.replace(/"/g, '""') + '"' : s; };
          return [hdr.map(esc).join(','), ...arr.map(r => hdr.map(h => esc(r?.[h])).join(','))].join('\n');
        }
        if (cn === 'RAND') return Math.random();
        if (cn === 'RAND_INT') {
          const a = Math.trunc(Number(evArgs[0]) || 0), b = Math.trunc(Number(evArgs[1]) || 100);
          const lo = Math.min(a, b), hi = Math.max(a, b);
          return lo + Math.floor(Math.random() * (hi - lo + 1));
        }
        if (cn === 'TO_INT') return Math.trunc(Number(evArgs[0]) || 0);
        if (cn === 'TO_FLOAT') return Number(evArgs[0]) || 0;
        if (cn === 'TO_STR') return String(evArgs[0] ?? '');
        if (cn === 'TRIM') return String(evArgs[0] ?? '').trim();
        if (cn === 'LOWER') return String(evArgs[0] ?? '').toLowerCase();
        if (cn === 'UPPER') return String(evArgs[0] ?? '').toUpperCase();
        if (cn === 'LEN') {
          const x = evArgs[0];
          if (Array.isArray(x) || typeof x === 'string') return x.length;
          if (x && typeof x === 'object') return Object.keys(x).length;
          return 0;
        }
        if (cn === 'CONTAINS') {
          const h = evArgs[0], n = evArgs[1];
          if (Array.isArray(h)) return h.includes(n);
          if (typeof h === 'string') return h.includes(String(n ?? ''));
          if (h && typeof h === 'object') return Object.prototype.hasOwnProperty.call(h, String(n ?? ''));
          return false;
        }
        if (cn === 'ROUND') {
          const d = Math.pow(10, Number(evArgs[1]) || 0);
          return Math.round((Number(evArgs[0]) || 0) * d) / d;
        }
        return null;
      }
      if (k === 'binary') {
        const l = evalExpr(v.left, resObj, itemCtx);
        const r = evalExpr(v.right, resObj, itemCtx);
        switch (v.op) {
          case 'Add': return (typeof l === 'string' || typeof r === 'string') ? (String(l ?? '') + String(r ?? '')) : ((Number(l) || 0) + (Number(r) || 0));
          case 'Sub': return (Number(l) || 0) - (Number(r) || 0);
          case 'Mul': return (Number(l) || 0) * (Number(r) || 0);
          case 'Div': return Number(r) ? (Number(l) / Number(r)) : 0;
          case 'Eq': return l === r;
          case 'Ne': return l !== r;
          case 'Lt': return Number(l) < Number(r);
          case 'Le': return Number(l) <= Number(r);
          case 'Gt': return Number(l) > Number(r);
          case 'Ge': return Number(l) >= Number(r);
          case 'And': return truthy(l) && truthy(r);
          case 'Or': return truthy(l) || truthy(r);
        }
      }
      if (k === 'not') return !truthy(evalExpr(v, resObj, itemCtx));
      if (k === 'ternary') {
        return truthy(evalExpr(v.cond, resObj, itemCtx))
          ? evalExpr(v.then_expr, resObj, itemCtx)
          : evalExpr(v.else_expr, resObj, itemCtx);
      }
      return null;
    }

    const computedGraph = {
      programRef: null,
      byId: new Map(),
      revDeps: new Map(),
      topo: [],
      dirty: new Set(),
      initialized: false
    };

    function ensureComputedGraph() {
      const prog = bundle?.program;
      if (!prog || !Array.isArray(prog.nodes)) return false;
      if (computedGraph.programRef === prog) return true;
      computedGraph.programRef = prog;
      computedGraph.byId.clear();
      computedGraph.revDeps.clear();
      computedGraph.topo = [];
      computedGraph.dirty.clear();
      computedGraph.initialized = false;

      const inDegree = new Map();
      const scanDeps = (val, out) => {
        if (!val || typeof val !== 'object') return;
        if (val.expr_kind === 'node_ref' && typeof val.value === 'string' && /^#[SC]/.test(val.value) && !val.value.startsWith('#CFG') && !val.value.startsWith('#CMP')) {
          out.add(val.value);
        } else if (val.expr_kind === 'str' && typeof val.value === 'string' && val.value.includes('#')) {
          const re = /#([SC][A-Za-z0-9_]*)/g;
          let m;
          while ((m = re.exec(val.value)) !== null) {
            if (!m[0].startsWith('#CFG') && !m[0].startsWith('#CMP')) out.add(m[0]);
          }
        }
        if (Array.isArray(val)) {
          for (const el of val) scanDeps(el, out);
        } else {
          for (const v of Object.values(val)) {
            if (v && typeof v === 'object') scanDeps(v, out);
          }
        }
      };

      for (const n of prog.nodes) {
        if (n.kind?.node_type === 'computed') {
          computedGraph.byId.set(n.id, n);
          inDegree.set(n.id, 0);
        }
      }
      for (const [cid, n] of computedGraph.byId.entries()) {
        const deps = new Set();
        scanDeps(n.kind.expr, deps);
        deps.delete(cid);
        for (const d of deps) {
          if (!computedGraph.revDeps.has(d)) computedGraph.revDeps.set(d, new Set());
          computedGraph.revDeps.get(d).add(cid);
          if (computedGraph.byId.has(d)) {
            inDegree.set(cid, (inDegree.get(cid) || 0) + 1);
          }
        }
      }

      const queue = [];
      for (const [cid, deg] of inDegree.entries()) {
        if (deg === 0) queue.push(cid);
      }
      while (queue.length > 0) {
        const cur = queue.shift();
        computedGraph.topo.push(cur);
        const dependents = computedGraph.revDeps.get(cur);
        if (!dependents) continue;
        for (const dep of dependents) {
          if (!computedGraph.byId.has(dep)) continue;
          const nextDeg = (inDegree.get(dep) || 1) - 1;
          inDegree.set(dep, nextDeg);
          if (nextDeg === 0) queue.push(dep);
        }
      }
      if (computedGraph.topo.length < computedGraph.byId.size) {
        for (const cid of computedGraph.byId.keys()) {
          if (!computedGraph.topo.includes(cid)) computedGraph.topo.push(cid);
        }
      }
      for (const cid of computedGraph.topo) computedGraph.dirty.add(cid);
      return true;
    }

    function markComputedDirty(sigId) {
      if (!sigId || !ensureComputedGraph()) return;
      const stack = [sigId];
      const seen = new Set();
      while (stack.length > 0) {
        const cur = stack.pop();
        const dependents = computedGraph.revDeps.get(cur);
        if (!dependents) continue;
        for (const cid of dependents) {
          if (seen.has(cid)) continue;
          seen.add(cid);
          computedGraph.dirty.add(cid);
          stack.push(cid);
        }
      }
    }

    function ensureComputedFresh(sigId) {
      if (computedGraph.dirty.has(sigId)) {
        recomputeComputedSignals();
      }
    }

    function recomputeComputedSignals() {
      const dirtyRoots = arguments[0];
      if (!ensureComputedGraph()) return;
      if (dirtyRoots) {
        if (Array.isArray(dirtyRoots)) dirtyRoots.forEach(markComputedDirty);
        else markComputedDirty(dirtyRoots);
      }
      if (computedGraph.initialized && computedGraph.dirty.size === 0) return;
      const toEval = computedGraph.dirty;
      for (const cid of computedGraph.topo) {
        if (computedGraph.initialized && !toEval.has(cid)) continue;
        const n = computedGraph.byId.get(cid);
        if (!n) continue;
        signals[cid] = evalExpr(n.kind.expr, null, null);
        toEval.delete(cid);
      }
      toEval.clear();
      computedGraph.initialized = true;
    }

/*__AION_CLIENT_EXT_JS__*/

    async function runNodeEvent(ui, evName, itemCtx) {
      const handlers = (ui.events || []).filter(e => e.event === evName);
      if (!handlers.length) return;
      const state = { needsRender: false, aborted: false };

      async function execActionList(actions, ctx, depth) {
        for (const inner of (actions || [])) {
          await execAction(inner, ctx, depth);
          if (state.aborted) return;
        }
      }

      async function execAction(act, ctx, depth) {
        if (!act || depth > 16 || state.aborted) return;
        if (act.action_kind === 'block') {
          const childCtx = { ...(ctx || {}), locals: { ...(ctx?.locals || {}) } };
          await execActionList(act.actions, childCtx, depth + 1);
          return;
        }
        if (act.action_kind === 'let' || act.action_kind === 'assign_local') {
          if (!ctx.locals) ctx.locals = {};
          ctx.locals[act.name] = evalExpr(act.value, null, ctx);
          return;
        }
        if (act.action_kind === 'for') {
          const list = evalExpr(act.iter, null, ctx);
          if (Array.isArray(list)) {
            if (!ctx.locals) ctx.locals = {};
            const hadItem = Object.prototype.hasOwnProperty.call(ctx.locals, act.item);
            const prevItem = ctx.locals[act.item];
            const hasIdx = Boolean(act.index);
            const hadIdx = hasIdx && Object.prototype.hasOwnProperty.call(ctx.locals, act.index);
            const prevIdx = hasIdx ? ctx.locals[act.index] : undefined;
            for (let i = 0; i < list.length; i++) {
              ctx.locals[act.item] = list[i];
              if (hasIdx) ctx.locals[act.index] = i;
              await execActionList(act.actions, ctx, depth + 1);
              if (state.aborted) break;
            }
            if (hadItem) ctx.locals[act.item] = prevItem; else delete ctx.locals[act.item];
            if (hasIdx) { if (hadIdx) ctx.locals[act.index] = prevIdx; else delete ctx.locals[act.index]; }
          }
          return;
        }
        if (act.action_kind === 'if') {
          if (truthy(evalExpr(act.cond, null, ctx))) {
            await execActionList(act.then_actions, ctx, depth + 1);
          } else if (act.else_actions) {
            await execActionList(act.else_actions, ctx, depth + 1);
          }
          return;
        }
        if (act.action_kind === 'generic' && act.name === 'RUN') {
          const actId = act.args?.[0]?.kind?.value;
          const actNode = (bundle?.program?.nodes || []).find(n => n.id === actId && n.kind?.node_type === 'action');
          if (actNode) {
            const params = actNode.kind.params || [];
            const callLocals = { ...(ctx?.locals || {}) };
            for (let pi = 0; pi < params.length; pi++) {
              const argExpr = act.args?.[pi + 1];
              callLocals[params[pi].name] = argExpr ? evalExpr(argExpr, null, ctx) : null;
            }
            const callCtx = { ...(ctx || {}), locals: callLocals };
            await execActionList(actNode.kind.actions, callCtx, depth + 1);
          }
          return;
        }
        await execSingleAction(act, ctx);
      }

      async function execSingleAction(act, itemCtx) {
        if (act.action_kind === 'generic') {
          if (act.name === 'NAV') {
            const target = act.args?.[0]?.kind?.value;
            if (target) {
              flushPersistedSignals();
              navigateTo(target);
              state.needsRender = false;
            }
            return;
          }
          if (act.name === 'BEEP') { aionBeep(); return; }
          if (act.name === 'CLIPBOARD') { aionClipboard(evalExpr(act.args?.[0], null, itemCtx)); return; }
          if (act.name === 'NOTIFY') {
            aionNotify(
              resolveText(String(evalExpr(act.args?.[0], null, itemCtx) ?? ''), itemCtx),
              resolveText(String(evalExpr(act.args?.[1], null, itemCtx) ?? ''), itemCtx)
            );
            return;
          }
          if (act.name === 'SETAT') {
            const sigId = act.args?.[0]?.kind?.value;
            const idx = Number(evalExpr(act.args?.[1], null, itemCtx));
            const val = evalExpr(act.args?.[2], null, itemCtx);
            if (sigId && Array.isArray(signals[sigId]) && idx >= 0 && idx < signals[sigId].length) {
              const cur = [...signals[sigId]];
              cur[idx] = val;
              signals[sigId] = cur;
              markComputedDirty(sigId);
              markDirtyPersist(sigId);
              state.needsRender = true;
            }
            return;
          }
          if (act.name === 'PUSH') {
            const sigId = act.args?.[0]?.kind?.value;
            const elem = evalExpr(act.args?.[1], null, itemCtx);
            if (sigId) {
              const cur = Array.isArray(signals[sigId]) ? [...signals[sigId]] : [];
              cur.push(elem);
              signals[sigId] = cur;
              markComputedDirty(sigId);
              markDirtyPersist(sigId);
              state.needsRender = true;
            }
            return;
          }
          if (act.name === 'REMOVE') {
            const sigId = act.args?.[0]?.kind?.value;
            const target = evalExpr(act.args?.[1], null, itemCtx);
            if (sigId && Array.isArray(signals[sigId])) {
              const cur = [...signals[sigId]];
              if (typeof target === 'number') cur.splice(target, 1);
              else {
                const idx = cur.indexOf(target);
                if (idx >= 0) cur.splice(idx, 1);
              }
              signals[sigId] = cur;
              markComputedDirty(sigId);
              markDirtyPersist(sigId);
              state.needsRender = true;
            }
            return;
          }
          if (act.name === 'UPDATE_WHERE') {
            const sigId = act.args?.[0]?.kind?.value;
            const field = String(evalExpr(act.args?.[1], null, itemCtx) ?? '');
            const matchVal = evalExpr(act.args?.[2], null, itemCtx);
            if (sigId && Array.isArray(signals[sigId])) {
              signals[sigId] = signals[sigId].map((el) => {
                if (el && typeof el === 'object' && el[field] === matchVal) {
                  const curCtx = { ...(itemCtx || {}), cur: el };
                  const patch = evalExpr(act.args?.[3], null, curCtx);
                  if (patch && typeof patch === 'object') {
                    return { ...el, ...patch };
                  }
                }
                return el;
              });
              markComputedDirty(sigId);
              markDirtyPersist(sigId);
              state.needsRender = true;
            }
            return;
          }
          if (act.name === 'REMOVE_WHERE') {
            const sigId = act.args?.[0]?.kind?.value;
            const field = String(evalExpr(act.args?.[1], null, itemCtx) ?? '');
            const matchVal = evalExpr(act.args?.[2], null, itemCtx);
            if (sigId && Array.isArray(signals[sigId])) {
              signals[sigId] = signals[sigId].filter((el) => !(el && typeof el === 'object' && el[field] === matchVal));
              markComputedDirty(sigId);
              markDirtyPersist(sigId);
              state.needsRender = true;
            }
            return;
          }
          if (act.name && act.name.includes('.')) {
            const dotIdx = act.name.indexOf('.');
            const alias = act.name.slice(0, dotIdx);
            const method = act.name.slice(dotIdx + 1);
            const evArgs = (act.args || []).map(a => evalExpr(a, null, itemCtx));
            try {
              await invokeClientExt(alias, method, evArgs);
            } catch (err) {
              await triggerErrHandler(ui, evName, err, itemCtx);
              state.aborted = true;
            }
            return;
          }
        }
        if (act.action_kind === 'toast') {
          showToast(resolveText(String(evalExpr(act.message, null, itemCtx) ?? ''), itemCtx));
          return;
        }
        if (act.action_kind === 'set') {
          const extCall = extractExtMemberCall(act.value);
          let nextVal;
          if (extCall) {
            const evArgs = extCall.args.map(a => evalExpr(a, null, itemCtx));
            try {
              nextVal = await invokeClientExt(extCall.alias, extCall.method, evArgs);
            } catch (err) {
              await triggerErrHandler(ui, evName, err, itemCtx);
              state.aborted = true;
              return;
            }
          } else {
            nextVal = evalExpr(act.value, null, itemCtx);
          }
          signals[act.signal] = coerceSignalValue(act.signal, nextVal);
          markComputedDirty(act.signal);
          markDirtyPersist(act.signal);
          state.needsRender = true;
          return;
        }
        if (act.action_kind === 'call') {
          const apiNode = bundle.program.nodes.find(n => n.id === act.api)?.kind;
          if (!apiNode) return;
          const payload = evalExpr(act.payload, null, itemCtx) || {};
          const srvNode = bundle.program.nodes.find(n => n.id === apiNode.srv_ref)?.kind;
          const isRemote = srvNode?.node_type === 'srv' && String(srvNode.protocol || '').toUpperCase() === 'REMOTE';
          const headers = { 'Content-Type': 'application/json', 'Accept': 'application/json' };
          let base = '';
          if (isRemote) {
            const urlProp = (srvNode.props || []).find(p => p.key === 'url')?.value;
            if (urlProp) base = String(urlProp).replace(/\/+$/, '');
            const authProp = (srvNode.props || []).find(p => p.key === 'auth')?.value;
            if (typeof authProp === 'string' && authProp) {
              if (authProp.startsWith('#S') || authProp.startsWith('#C')) {
                const tok = signals[authProp];
                if (tok) headers['Authorization'] = 'Bearer ' + String(tok);
              } else {
                const resolvedAuth = resolveText(authProp, itemCtx);
                if (resolvedAuth) headers['Authorization'] = resolvedAuth;
              }
            }
            const applyHdrs = (propsList) => {
              const hMap = (propsList || []).find(p => p.key === 'headers')?.value;
              if (hMap && typeof hMap === 'object' && !Array.isArray(hMap)) {
                for (const [hk, hv] of Object.entries(hMap)) {
                  if (typeof hv === 'string' && (hv.startsWith('#S') || hv.startsWith('#C'))) {
                    const v = signals[hv];
                    if (v !== undefined && v !== null && String(v) !== '') headers[hk] = String(v);
                  } else if (typeof hv === 'string') {
                    headers[hk] = resolveText(hv, itemCtx);
                  } else if (hv !== undefined && hv !== null) {
                    headers[hk] = String(hv);
                  }
                }
              }
            };
            applyHdrs(srvNode.props);
            applyHdrs(apiNode.props);
          }
          const remaining = { ...payload };
          let resolvedPath = String(apiNode.path || '');
          resolvedPath = resolvedPath.replace(/:([A-Za-z_][A-Za-z0-9_]*)|\{([A-Za-z_][A-Za-z0-9_]*)\}/g, (m, k1, k2) => {
            const key = k1 || k2;
            if (key in remaining) {
              const v = remaining[key];
              delete remaining[key];
              return encodeURIComponent(String(v ?? ''));
            }
            return m;
          });
          const method = apiNode.method.toUpperCase();
          let finalUrl = base + resolvedPath;
          if ((method === 'GET' || method === 'DELETE') && Object.keys(remaining).length > 0) {
            const qs = new URLSearchParams();
            for (const [k, v] of Object.entries(remaining)) {
              if (v !== undefined && v !== null) qs.append(k, String(v));
            }
            const qstr = qs.toString();
            if (qstr) finalUrl += (finalUrl.includes('?') ? '&' : '?') + qstr;
          }
          try {
            const resp = await fetch(finalUrl, {
              method,
              headers,
              body: (method === 'GET' || method === 'DELETE') ? undefined : JSON.stringify(remaining)
            });
            const data = await resp.json().catch(() => ({}));
            document.getElementById('api-view').textContent = JSON.stringify(data, null, 2);
            const acceptStatus = (apiNode.props || []).find(p => p.key === 'accept_status')?.value;
            const isAccepted = resp.ok || (Array.isArray(acceptStatus) && acceptStatus.includes(resp.status));
            if (!isAccepted) {
              const httpErr = new Error((data && data.error) || ('HTTP ' + resp.status));
              httpErr.status = resp.status;
              httpErr.body = data;
              throw httpErr;
            }
            if (act.bind) {
              signals[act.bind.signal] = evalExpr(act.bind.value, data, itemCtx);
              markComputedDirty(act.bind.signal);
              markDirtyPersist(act.bind.signal);
              state.needsRender = true;
            }
            showToast('Respuesta OK de ' + act.api);
          } catch (err) {
            await triggerErrHandler(ui, evName, err, itemCtx);
            state.aborted = true;
          }
        }
      }

      for (const handler of handlers) {
        if (handler.guard && !truthy(evalExpr(handler.guard, null, itemCtx))) continue;
        state.aborted = false;
        const rootCtx = { ...(itemCtx || {}), locals: { ...(itemCtx?.locals || {}) } };
        await execAction(handler.action, rootCtx, 0);
      }

      if (state.needsRender) {
        recomputeComputedSignals();
        savePersistedSignals();
        renderStage();
      }
    }

    async function handleNodeClick(ui) {
      return runNodeEvent(ui, 'tap', null);
    }

    // Swipe-to-reveal actions for dynamic LIST rows (`swipe_start` / `swipe_end`).
    function wrapSwipeRow(rowEl, startId, endId, nodeMap, itemCtx) {
      const wrap = document.createElement('div');
      wrap.className = 'aion-swipe-row';
      wrap.style.cssText = 'position:relative;overflow:hidden;flex:none;border-radius:' + (rowEl.style.borderRadius || '0');
      const makePanel = (id, side) => {
        if (!id) return null;
        const panel = document.createElement('div');
        panel.style.cssText = 'position:absolute;top:0;bottom:0;display:flex;align-items:stretch;' + side + ':0;';
        const c = renderDynamicNode(id, nodeMap, itemCtx);
        if (c) {
          c.style.height = '100%';
          c.style.borderRadius = '0';
          c.style.border = 'none';
          c.style.boxSizing = 'border-box';
          panel.appendChild(c);
        }
        wrap.appendChild(panel);
        return panel;
      };
      const startPanel = makePanel(startId, 'left');
      const endPanel = makePanel(endId, 'right');
      const fg = document.createElement('div');
      fg.style.cssText = 'position:relative;touch-action:pan-y;background:#FFFFFF;';
      fg.appendChild(rowEl);
      wrap.appendChild(fg);
      let x = 0, startX = 0, startY = 0, base = 0, dragging = false, moved = false;
      const maxStart = () => (startPanel ? startPanel.offsetWidth : 0);
      const maxEnd = () => (endPanel ? endPanel.offsetWidth : 0);
      const setX = (v, animate) => {
        x = Math.max(-maxEnd(), Math.min(maxStart(), v));
        fg.style.transition = animate ? 'transform .18s ease-out' : 'none';
        fg.style.transform = 'translateX(' + x + 'px)';
      };
      fg.addEventListener('pointerdown', ev => {
        if (ev.button !== undefined && ev.button !== 0) return;
        dragging = true; moved = false;
        startX = ev.clientX; startY = ev.clientY; base = x;
      });
      fg.addEventListener('pointermove', ev => {
        if (!dragging) return;
        const dx = ev.clientX - startX, dy = ev.clientY - startY;
        if (!moved) {
          if (Math.abs(dx) < 6 || Math.abs(dx) < Math.abs(dy)) return;
          moved = true;
          try { fg.setPointerCapture(ev.pointerId); } catch (_) {}
        }
        setX(base + dx, false);
      });
      const endDrag = () => {
        if (!dragging) return;
        dragging = false;
        if (!moved) return;
        if (x > 0) setX(x > maxStart() / 2 ? maxStart() : 0, true);
        else setX(-x > maxEnd() / 2 ? -maxEnd() : 0, true);
      };
      fg.addEventListener('pointerup', endDrag);
      fg.addEventListener('pointercancel', endDrag);
      // Swallow the click after a drag (or while open) so the row's own @tap does not fire.
      fg.addEventListener('click', ev => {
        if (moved) { moved = false; ev.stopPropagation(); ev.preventDefault(); }
        else if (x !== 0) { setX(0, true); ev.stopPropagation(); ev.preventDefault(); }
      }, true);
      return wrap;
    }

    function renderDynamicNode(tplId, nodeMap, itemCtx) {
      const ui = nodeMap[tplId];
      if (!ui || ui.node_type !== 'ui') return null;
      if (!evalUiVisible(ui, itemCtx)) return null;
      if (ui.widget === 'TXT') {
        const span = document.createElement('span');
        span.style.fontSize = (getUiArg(ui, 'size', 0) ?? 14) + 'px';
        span.style.fontWeight = String(getUiArg(ui, 'weight', 1) ?? 400);
        span.style.color = resolveColor(getUiArg(ui, 'color', 2), '#0F172A');
        const wArg = (ui?.args || []).find(a => a?.arg_kind === 'named' && a.value?.key === 'w')?.value?.value;
        if (wArg) {
          span.style.display = 'inline-block';
          span.style.boxSizing = 'border-box';
          span.style.flexShrink = '0';
          if (wArg.arg_kind === 'percent') span.style.width = wArg.value + '%';
          else if (typeof wArg.value === 'number') span.style.width = wArg.value + 'px';
        }
        const maxWArg = (ui?.args || []).find(a => a?.arg_kind === 'named' && a.value?.key === 'max_w')?.value?.value;
        if (maxWArg && typeof maxWArg.value === 'number') {
          span.style.maxWidth = maxWArg.value + 'px';
        }
        const alignArg = getUiArg(ui, 'align', null);
        if (alignArg === 'center' || alignArg === 'right' || alignArg === 'left') span.style.textAlign = alignArg;
        if (getUiArg(ui, 'ellipsis', null) === true) {
          span.style.overflow = 'hidden';
          span.style.textOverflow = 'ellipsis';
          span.style.whiteSpace = 'nowrap';
          if (!span.style.display) span.style.display = 'block';
        } else if (getUiArg(ui, 'wrap', null) === true) {
          span.style.whiteSpace = 'normal';
          span.style.wordBreak = 'break-word';
        }
        if (ui.body?.body_kind === 'text') span.textContent = resolveText(ui.body.value.template, itemCtx);
        return span;
      }
      if (ui.widget === 'ICON') {
        const size = getUiArg(ui, 'size', 0) ?? 24;
        const color = resolveColor(getUiArg(ui, 'color', 1), '#0F172A');
        const name = ui.body?.body_kind === 'text' ? resolveText(ui.body.value.template, itemCtx).trim() : '';
        const d = (bundle.icons && bundle.icons[name]) || '';
        const el = document.createElement('span');
        el.style.display = 'inline-flex';
        el.style.alignItems = 'center';
        el.style.justifyContent = 'center';
        el.style.flexShrink = '0';
        el.style.pointerEvents = 'none';
        const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
        svg.setAttribute('viewBox', '0 0 24 24');
        svg.setAttribute('width', String(size));
        svg.setAttribute('height', String(size));
        svg.setAttribute('fill', 'none');
        svg.setAttribute('stroke', color);
        svg.setAttribute('stroke-width', '2');
        svg.setAttribute('stroke-linecap', 'round');
        svg.setAttribute('stroke-linejoin', 'round');
        if (d) {
          const p = document.createElementNS('http://www.w3.org/2000/svg', 'path');
          p.setAttribute('d', d);
          svg.appendChild(p);
        }
        el.appendChild(svg);
        return el;
      }
      if (ui.widget === 'BTN') {
        const btn = document.createElement('button');
        btn.className = 'aion-btn';
        btn.style.display = 'inline-flex';
        btn.style.alignItems = 'center';
        btn.style.justifyContent = 'center';
        btn.style.width = (getUiArg(ui, 'w', 0) ?? 90) + 'px';
        btn.style.height = (getUiArg(ui, 'h', 1) ?? 32) + 'px';
        btn.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 6) + 'px';
        btn.style.background = resolveColor(getUiArg(ui, 'bg', 3), '#2563EB');
        applyBorderStyle(btn, getUiArg(ui, 'border', null));
        applyShadowStyle(btn, getUiArg(ui, 'shadow', null));
        btn.onclick = () => runNodeEvent(ui, 'tap', itemCtx);
        for (const ch of (ui.body?.body_kind === 'children' ? ui.body.value : [])) {
          const c = renderDynamicNode(ch, nodeMap, itemCtx);
          if (c) btn.appendChild(c);
        }
        return btn;
      }
      const div = document.createElement('div');
      div.style.display = 'flex';
      const dir = getUiArg(ui, 'dir', 0);
      div.style.flexDirection = (dir === 'h' || dir === 'row') ? 'row' : 'column';
      const j = getUiArg(ui, 'justify', 1);
      div.style.justifyContent = (j === 'sb' || j === 'space_between') ? 'space-between' : (j === 'sa' || j === 'space_around') ? 'space-around' : (j === 'c' || j === 'center') ? 'center' : (j === 'e' || j === 'end') ? 'flex-end' : 'flex-start';
      const al = getUiArg(ui, 'align', 2);
      div.style.alignItems = (al === 's' || al === 'start') ? 'flex-start' : (al === 'e' || al === 'end') ? 'flex-end' : (al === 'st' || al === 'stretch') ? 'stretch' : 'center';
      div.style.gap = (getUiArg(ui, 'gap', 3) ?? 8) + 'px';
      const pad = getUiArg(ui, 'pad', null);
      const padX = getUiArg(ui, 'pad_x', null) ?? pad;
      const padY = getUiArg(ui, 'pad_y', null) ?? pad;
      div.style.padding = (padY !== undefined ? padY : 0) + 'px ' + (padX !== undefined ? padX : 0) + 'px';
      const bg = resolveColor(getUiArg(ui, 'bg', null), null);
      div.style.background = bg || 'transparent';
      div.style.borderRadius = (getUiArg(ui, 'r', null) ?? 0) + 'px';
      const bdr = resolveColor(getUiArg(ui, 'border', null), null);
      if (bdr) applyBorderStyle(div, bdr); else div.style.border = 'none';
      applyShadowStyle(div, getUiArg(ui, 'shadow', null));
      const wArg = (ui?.args || []).find(a => a?.arg_kind === 'named' && a.value?.key === 'w')?.value?.value;
      if (wArg) {
        if (wArg.arg_kind === 'percent') {
          div.style.width = wArg.value + '%';
          div.style.flexShrink = '0';
        } else if (typeof wArg.value === 'number') {
          div.style.width = wArg.value + 'px';
          div.style.flexShrink = '0';
        }
      }
      const hArg = (ui?.args || []).find(a => a?.arg_kind === 'named' && a.value?.key === 'h')?.value?.value;
      if (hArg) {
        if (hArg.arg_kind === 'percent') div.style.minHeight = hArg.value + '%';
        else if (typeof hArg.value === 'number') div.style.minHeight = hArg.value + 'px';
      }
      for (const ch of (ui.body?.body_kind === 'children' ? ui.body.value : [])) {
        const c = renderDynamicNode(ch, nodeMap, itemCtx);
        if (c) div.appendChild(c);
      }
      return div;
    }

    function summarizeForInspector(val) {
      if (Array.isArray(val) && val.length > 25) {
        return [...val.slice(0, 5), `... (+${val.length - 5} items)`];
      }
      if (typeof val === 'string' && val.length > 500) {
        return val.slice(0, 500) + `... (+${val.length - 500} chars)`;
      }
      return val;
    }

    function updateSignalsUI() {
      recomputeComputedSignals();
      const displaySignals = {};
      for (const [k, v] of Object.entries(signals)) {
        displaySignals[k] = (sensitiveSet.has(k) && v !== '' && v !== null && v !== undefined) ? '••••••••' : summarizeForInspector(v);
      }
      document.getElementById('signals-view').textContent = JSON.stringify(displaySignals, null, 2);
      for (const el of document.querySelectorAll('[data-template]')) {
        const nextText = resolveText(el.dataset.template);
        if (el.textContent !== nextText) el.textContent = nextText;
      }
    }

    function renderStage() {
      recomputeComputedSignals();
      if (window.__aionTicking && ['INPUT', 'TEXTAREA', 'SELECT'].includes(document.activeElement?.tagName)) {
        updateSignalsUI();
        return;
      }
      const stage = document.getElementById('stage');
      const vp = bundle.layout.viewport;
      const prevActive = document.activeElement;
      const focusSnapshot = (prevActive && prevActive.dataset && prevActive.dataset.aionId)
        ? {
            id: prevActive.dataset.aionId,
            start: typeof prevActive.selectionStart === 'number' ? prevActive.selectionStart : null,
            end: typeof prevActive.selectionEnd === 'number' ? prevActive.selectionEnd : null
          }
        : null;
      stage.style.width = vp.width + 'px';
      stage.style.height = vp.height + 'px';
      stage.innerHTML = '';

      const nodeMap = {};
      for (const n of bundle.program.nodes) nodeMap[n.id] = n.kind;
      const parentMap = {};
      for (const [id, b] of Object.entries(bundle.layout.boxes)) {
        if (b.parent) parentMap[id] = b.parent;
      }
      initRouters();

      const elMap = {};
      const scrollContainers = new Set();
      function findScrollAncestor(id) {
        let cur = parentMap[id];
        while (cur) {
          if (scrollContainers.has(cur) && elMap[cur]) return cur;
          cur = parentMap[cur];
        }
        return null;
      }

      for (const id of bundle.layout.paint_order) {
        const box = bundle.layout.boxes[id];
        const ui = nodeMap[id];
        if (!box || !ui || ui.node_type !== 'ui') continue;
        if (!isNodeVisible(id, nodeMap, parentMap)) continue;

        let el;
        if (ui.widget === 'BTN') {
          el = document.createElement('button');
          el.className = 'aion-node aion-btn';
          const radius = getUiArg(ui, 'r', 2) ?? 6;
          const bg = resolveColor(getUiArg(ui, 'bg', 3), '#2563EB');
          el.style.borderRadius = radius + 'px';
          el.style.background = bg;
          applyBorderStyle(el, getUiArg(ui, 'border', null));
          applyShadowStyle(el, getUiArg(ui, 'shadow', null));
          const focusRing = resolveColor(getUiArg(ui, 'focus_border', null), null)
            || resolveThemeTokenColor('accent_dark')
            || resolveThemeTokenColor('accent');
          if (focusRing) el.style.setProperty('--aion-focus-ring', focusRing);
          el.onclick = () => handleNodeClick(ui);
        } else if (ui.widget === 'INP') {
          const isMultiline = hasUiFlag(ui, 'multiline');
          const inpEl = document.createElement(isMultiline ? 'textarea' : 'input');
          const floatLabel = getUiArg(ui, 'label', null);
          const focusBorder = resolveColor(getUiArg(ui, 'focus_border', null), null);
          inpEl.className = floatLabel ? 'aion-inp' : 'aion-node aion-inp';
          if (!isMultiline) inpEl.type = String(getUiArg(ui, 'type', null) || 'text');
          else { inpEl.style.padding = '8px 12px'; inpEl.style.resize = 'none'; }
          const radius = getUiArg(ui, 'r', 2) ?? 6;
          const bg = resolveColor(getUiArg(ui, 'bg', 3), '#FFFFFF');
          const boundSig = getUiArg(ui, 'bind', 4);
          inpEl.style.borderRadius = radius + 'px';
          inpEl.style.background = bg;
          const inpColor = resolveColor(getUiArg(ui, 'color', null), null);
          if (inpColor) inpEl.style.color = inpColor;
          applyBorderStyle(inpEl, getUiArg(ui, 'border', null));
          applyShadowStyle(inpEl, getUiArg(ui, 'shadow', null));
          const phColor = resolveColor(getUiArg(ui, 'placeholder_color', null), null);
          if (phColor) inpEl.style.setProperty('--aion-ph', phColor);
          if (focusBorder) inpEl.style.setProperty('--aion-focus-border', focusBorder);
          if (floatLabel) inpEl.placeholder = ' ';
          else if (ui.body?.body_kind === 'text') inpEl.placeholder = ui.body.value.template;
          if (boundSig) {
            inpEl.dataset.aionId = id;
            inpEl.value = signals[boundSig] ?? '';
            const debounceMs = Math.max(0, Number(getUiArg(ui, 'debounce_ms', null) ?? 0) || 0);
            let inpTimer = null;
            inpEl.addEventListener('input', e => {
              const val = e.target.value;
              const applyInput = () => {
                signals[boundSig] = coerceSignalValue(boundSig, val);
                markComputedDirty(boundSig);
                markDirtyPersist(boundSig);
                savePersistedSignals();
                updateSignalsUI();
              };
              if (debounceMs > 0) {
                if (inpTimer) clearTimeout(inpTimer);
                inpTimer = setTimeout(() => {
                  inpTimer = null;
                  applyInput();
                }, debounceMs);
              } else {
                applyInput();
              }
            });
          }
          if (floatLabel) {
            const wrap = document.createElement('div');
            wrap.className = 'aion-node aion-inp-wrap' + (isMultiline ? ' aion-multiline' : '');
            wrap.style.setProperty('--aion-inp-bg', bg);
            if (phColor) wrap.style.setProperty('--aion-ph', phColor);
            if (focusBorder) wrap.style.setProperty('--aion-focus-border', focusBorder);
            const lblEl = document.createElement('label');
            lblEl.className = 'aion-inp-lbl';
            lblEl.textContent = resolveText(String(floatLabel), null);
            wrap.appendChild(inpEl);
            wrap.appendChild(lblEl);
            el = wrap;
          } else {
            el = inpEl;
          }
        } else if (ui.widget === 'SEL' || ui.widget === 'SELECT') {
          const radius = getUiArg(ui, 'r', 2) ?? 6;
          const bg = resolveColor(getUiArg(ui, 'bg', 3), '#FFFFFF');
          const boundSig = getUiArg(ui, 'bind', 4);
          const selColor = resolveColor(getUiArg(ui, 'color', null), '#0F172A');
          const isSearchable = getUiArg(ui, 'searchable', null) === true;
          const opts = extractSelectOptions(ui);
          const curVal = boundSig ? String(signals[boundSig] ?? '') : '';
          if (isSearchable) {
            el = document.createElement('button');
            el.type = 'button';
            el.className = 'aion-node aion-sel';
            el.style.borderRadius = radius + 'px';
            el.style.background = bg;
            el.style.color = selColor;
            el.style.display = 'flex';
            el.style.alignItems = 'center';
            el.style.justifyContent = 'space-between';
            el.style.padding = '0 10px';
            el.style.cursor = 'pointer';
            el.style.textAlign = 'left';
            el.style.border = '1px solid #CBD5E1';
            applyBorderStyle(el, getUiArg(ui, 'border', null));
            applyShadowStyle(el, getUiArg(ui, 'shadow', null));
            const placeholder = getUiArg(ui, 'placeholder', null) || (ui.body?.body_kind === 'text' ? (ui.body.value?.template || 'Buscar...') : 'Buscar...');
            const matched = opts.find(o => o.value === curVal);
            const lblSpan = document.createElement('span');
            lblSpan.style.overflow = 'hidden';
            lblSpan.style.textOverflow = 'ellipsis';
            lblSpan.style.whiteSpace = 'nowrap';
            lblSpan.textContent = matched ? resolveText(matched.label, null) : (curVal || placeholder);
            if (!matched && !curVal) lblSpan.style.opacity = '0.6';
            const caret = document.createElement('span');
            caret.textContent = '▾';
            caret.style.marginLeft = '8px';
            caret.style.opacity = '0.65';
            el.appendChild(lblSpan);
            el.appendChild(caret);
            el.addEventListener('click', ev => {
              ev.stopPropagation();
              document.querySelectorAll('.aion-search-pop').forEach(p => p.remove());
              const rect = el.getBoundingClientRect();
              const pop = document.createElement('div');
              pop.className = 'aion-search-pop';
              pop.style.cssText = 'position:fixed;z-index:99999;background:#FFFFFF;border:1px solid #CBD5E1;border-radius:10px;box-shadow:0 12px 32px rgba(15,23,42,.18);padding:8px;display:flex;flex-direction:column;gap:6px;';
              pop.style.left = Math.max(8, Math.min(rect.left, window.innerWidth - Math.max(rect.width, 240) - 8)) + 'px';
              pop.style.top = Math.min(rect.bottom + 4, window.innerHeight - 280) + 'px';
              pop.style.width = Math.max(rect.width, 240) + 'px';
              const searchInp = document.createElement('input');
              searchInp.type = 'text';
              searchInp.placeholder = placeholder;
              searchInp.style.cssText = 'width:100%;box-sizing:border-box;padding:8px 10px;border:1px solid #CBD5E1;border-radius:6px;font-size:13px;outline:none;color:#0F172A;background:#F8FAFC;';
              const listBox = document.createElement('div');
              listBox.style.cssText = 'max-height:220px;overflow-y:auto;display:flex;flex-direction:column;gap:2px;';
              const closePop = () => { pop.remove(); document.removeEventListener('click', onDocClick); };
              const onDocClick = e2 => { if (!pop.contains(e2.target) && e2.target !== el) closePop(); };
              const renderMatches = q => {
                listBox.innerHTML = '';
                const needle = String(q || '').trim().toLowerCase();
                const allMatches = needle ? opts.filter(o => o.label.toLowerCase().includes(needle) || o.value.toLowerCase().includes(needle)) : opts;
                const cap = 100;
                const slice = allMatches.slice(0, cap);
                if (slice.length === 0) {
                  const empty = document.createElement('div');
                  empty.textContent = 'Sin resultados';
                  empty.style.cssText = 'padding:8px;font-size:12px;color:#64748B;text-align:center;';
                  listBox.appendChild(empty);
                  return;
                }
                for (const o of slice) {
                  const row = document.createElement('div');
                  row.textContent = resolveText(o.label, null);
                  row.style.cssText = 'padding:7px 10px;border-radius:6px;font-size:13px;cursor:pointer;color:#0F172A;' + (o.value === curVal ? 'background:#EFF6FF;font-weight:600;color:#1D4ED8;' : '');
                  row.addEventListener('mouseenter', () => { if (o.value !== curVal) row.style.background = '#F1F5F9'; });
                  row.addEventListener('mouseleave', () => { if (o.value !== curVal) row.style.background = 'transparent'; });
                  row.addEventListener('click', async () => {
                    closePop();
                    if (boundSig) {
                      signals[boundSig] = coerceSignalValue(boundSig, o.value);
                      markComputedDirty(boundSig);
                      markDirtyPersist(boundSig);
                      recomputeComputedSignals();
                      savePersistedSignals();
                    }
                    await runNodeEvent(ui, 'change', null);
                    await runNodeEvent(ui, 'tap', null);
                    renderStage();
                  });
                  listBox.appendChild(row);
                }
                if (allMatches.length > cap) {
                  const more = document.createElement('div');
                  more.textContent = '+' + (allMatches.length - cap) + ' más — escribe para filtrar';
                  more.style.cssText = 'padding:6px;font-size:11px;color:#64748B;text-align:center;';
                  listBox.appendChild(more);
                }
              };
              searchInp.addEventListener('input', () => renderMatches(searchInp.value));
              pop.appendChild(searchInp);
              pop.appendChild(listBox);
              document.body.appendChild(pop);
              renderMatches('');
              setTimeout(() => { searchInp.focus(); document.addEventListener('click', onDocClick); }, 0);
            });
          } else {
            el = document.createElement('select');
            el.className = 'aion-node aion-sel';
            el.style.borderRadius = radius + 'px';
            el.style.background = bg;
            if (selColor) el.style.color = selColor;
            applyBorderStyle(el, getUiArg(ui, 'border', null));
            applyShadowStyle(el, getUiArg(ui, 'shadow', null));
            for (const o of opts) {
              const optEl = document.createElement('option');
              optEl.value = o.value;
              optEl.textContent = resolveText(o.label, null);
              if (o.value === curVal) optEl.selected = true;
              el.appendChild(optEl);
            }
            el.addEventListener('change', async e => {
              if (boundSig) {
                signals[boundSig] = coerceSignalValue(boundSig, e.target.value);
                markComputedDirty(boundSig);
                markDirtyPersist(boundSig);
                recomputeComputedSignals();
                savePersistedSignals();
              }
              await runNodeEvent(ui, 'change', null);
              await runNodeEvent(ui, 'tap', null);
              renderStage();
            });
          }
        } else if (ui.widget === 'SW' || ui.widget === 'SWITCH') {
          const boundSig = getUiArg(ui, 'bind', 4);
          const offBg = resolveColor(getUiArg(ui, 'off', 2), '#CBD5E1');
          const onBg = resolveColor(getUiArg(ui, 'on', 3), '#2563EB');
          const isOn = boundSig ? truthy(signals[boundSig]) : false;
          el = document.createElement('button');
          el.className = 'aion-node';
          el.setAttribute('role', 'switch');
          el.setAttribute('aria-checked', String(isOn));
          el.style.border = '0';
          el.style.cursor = 'pointer';
          el.style.padding = '3px';
          el.style.borderRadius = '999px';
          el.style.background = isOn ? onBg : offBg;
          el.style.justifyContent = isOn ? 'flex-end' : 'flex-start';
          const knob = document.createElement('span');
          const ks = Math.max(12, box.height - 6);
          knob.style.width = ks + 'px';
          knob.style.height = ks + 'px';
          knob.style.borderRadius = '50%';
          knob.style.background = '#FFFFFF';
          knob.style.boxShadow = '0 1px 3px rgba(0,0,0,.25)';
          el.appendChild(knob);
          el.onclick = async () => {
            if (boundSig) {
              signals[boundSig] = !truthy(signals[boundSig]);
              markComputedDirty(boundSig);
              markDirtyPersist(boundSig);
              savePersistedSignals();
            }
            await runNodeEvent(ui, 'change', null);
            await runNodeEvent(ui, 'tap', null);
            renderStage();
          };
        } else if (ui.widget === 'IMG') {
          el = document.createElement('img');
          el.className = 'aion-node';
          el.style.pointerEvents = 'none';
          el.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 0) + 'px';
          el.style.objectFit = getUiArg(ui, 'fit', 3) === 'contain' ? 'contain' : 'cover';
          el.style.background = '#E2E8F0';
          if (ui.body?.body_kind === 'text') el.src = resolveText(ui.body.value.template, null);
        } else if (ui.widget === 'ICON') {
          const size = getUiArg(ui, 'size', 0) ?? 24;
          const color = resolveColor(getUiArg(ui, 'color', 1), '#0F172A');
          const name = ui.body?.body_kind === 'text' ? resolveText(ui.body.value.template, null).trim() : '';
          const d = (bundle.icons && bundle.icons[name]) || '';
          el = document.createElement('div');
          el.className = 'aion-node';
          el.style.pointerEvents = 'none';
          el.style.justifyContent = 'center';
          el.style.alignItems = 'center';
          const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
          svg.setAttribute('viewBox', '0 0 24 24');
          svg.setAttribute('width', String(size));
          svg.setAttribute('height', String(size));
          svg.setAttribute('fill', 'none');
          svg.setAttribute('stroke', color);
          svg.setAttribute('stroke-width', '2');
          svg.setAttribute('stroke-linecap', 'round');
          svg.setAttribute('stroke-linejoin', 'round');
          if (d) {
            const p = document.createElementNS('http://www.w3.org/2000/svg', 'path');
            p.setAttribute('d', d);
            svg.appendChild(p);
          }
          el.appendChild(svg);
        } else if (ui.widget === 'CANVAS') {
          const bgHex = getUiArg(ui, 'bg', 2) ?? '#0F172A';
          const cmdSig = getUiArg(ui, 'bind', 3);
          const cmds = Array.isArray(sigVal(cmdSig)) ? sigVal(cmdSig) : [];
          el = document.createElement('canvas');
          el.className = 'aion-node';
          const hasEvents = (ui.events || []).length > 0;
          el.style.pointerEvents = hasEvents ? 'auto' : 'none';
          el.style.cursor = hasEvents ? 'crosshair' : 'default';
          el.style.touchAction = 'none';
          const dpr = window.devicePixelRatio || 1;
          el.width = Math.max(1, Math.round(box.width * dpr));
          el.height = Math.max(1, Math.round(box.height * dpr));
          const ctx = el.getContext('2d');
          if (ctx) {
            ctx.scale(dpr, dpr);
            ctx.fillStyle = bgHex;
            ctx.fillRect(0, 0, box.width, box.height);
            for (const c of cmds) {
              if (!c || typeof c !== 'object') continue;
              const op = c.op;
              ctx.save();
              ctx.lineCap = 'round';
              ctx.lineJoin = 'round';
              if (op === 'rect') {
                const r = Number(c.r) || 0;
                ctx.beginPath();
                if (r > 0 && ctx.roundRect) ctx.roundRect(Number(c.x)||0, Number(c.y)||0, Number(c.w)||0, Number(c.h)||0, r);
                else ctx.rect(Number(c.x)||0, Number(c.y)||0, Number(c.w)||0, Number(c.h)||0);
                if (c.fill) { ctx.fillStyle = c.fill; ctx.fill(); }
                if (c.stroke) { ctx.strokeStyle = c.stroke; ctx.lineWidth = Number(c.sw)||2; ctx.stroke(); }
              } else if (op === 'circle') {
                ctx.beginPath();
                ctx.arc(Number(c.cx)||0, Number(c.cy)||0, Math.max(0, Number(c.r)||0), 0, Math.PI * 2);
                if (c.fill) { ctx.fillStyle = c.fill; ctx.fill(); }
                if (c.stroke) { ctx.strokeStyle = c.stroke; ctx.lineWidth = Number(c.sw)||2; ctx.stroke(); }
              } else if (op === 'arc') {
                const st = ((Number(c.start)||0) * Math.PI) / 180;
                const sw = ((Number(c.sweep)||90) * Math.PI) / 180;
                ctx.beginPath();
                ctx.arc(Number(c.cx)||0, Number(c.cy)||0, Math.max(0, Number(c.r)||0), st, st + sw, sw < 0);
                ctx.strokeStyle = c.stroke || '#2563EB';
                ctx.lineWidth = Number(c.sw)||2;
                ctx.stroke();
              } else if (op === 'line') {
                ctx.beginPath();
                ctx.moveTo(Number(c.x1)||0, Number(c.y1)||0);
                ctx.lineTo(Number(c.x2)||0, Number(c.y2)||0);
                ctx.strokeStyle = c.stroke || '#FFFFFF';
                ctx.lineWidth = Number(c.sw)||2;
                ctx.stroke();
              } else if (op === 'path' && c.d) {
                const p2d = new Path2D(String(c.d));
                if (c.fill) { ctx.fillStyle = c.fill; ctx.fill(p2d); }
                if (c.stroke) { ctx.strokeStyle = c.stroke; ctx.lineWidth = Number(c.sw)||2; ctx.stroke(p2d); }
              } else if (op === 'text') {
                ctx.font = (Number(c.size)||14) + 'px -apple-system, BlinkMacSystemFont, sans-serif';
                ctx.fillStyle = c.color || '#FFFFFF';
                ctx.fillText(String(c.text ?? ''), Number(c.x)||0, Number(c.y)||0);
              } else if (op === 'pixel') {
                const sz = Math.max(1, Number(c.size)||1);
                ctx.fillStyle = c.color || '#FFFFFF';
                ctx.fillRect(Number(c.x)||0, Number(c.y)||0, sz, sz);
              } else if (op === 'pixels' && Array.isArray(c.pts)) {
                const sz = Math.max(1, Number(c.size)||1);
                for (const pt of c.pts) {
                  if (Array.isArray(pt)) {
                    ctx.fillStyle = pt[2] || c.color || '#FFFFFF';
                    ctx.fillRect(Number(pt[0])||0, Number(pt[1])||0, sz, sz);
                  } else if (pt && typeof pt === 'object') {
                    ctx.fillStyle = pt.color || c.color || '#FFFFFF';
                    ctx.fillRect(Number(pt.x)||0, Number(pt.y)||0, sz, sz);
                  }
                }
              }
              ctx.restore();
            }
          }
          if (hasEvents) {
            const firePt = async (evName, ev) => {
              const rect = el.getBoundingClientRect();
              const pt = { x: Math.round(ev.clientX - rect.left), y: Math.round(ev.clientY - rect.top) };
              await runNodeEvent(ui, evName, { item: pt, index: 0 });
              renderStage();
            };
            el.onpointerdown = (ev) => { el._aionDown = true; firePt('tap', ev); };
            el.onpointermove = (ev) => {
              if (el._aionDown) firePt('drag', ev);
              else if ((ui.events || []).some(e => e.event === 'hover')) firePt('hover', ev);
            };
            el.onpointerup = () => { el._aionDown = false; };
            el.onpointerleave = () => { el._aionDown = false; };
          }
        } else if (ui.widget === 'PROG') {
          el = document.createElement('div');
          el.className = 'aion-node';
          el.style.pointerEvents = 'none';
          el.style.overflow = 'hidden';
          el.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 6) + 'px';
          el.style.background = getUiArg(ui, 'track', 3) ?? '#E2E8F0';
          const fill = document.createElement('div');
          fill.style.height = '100%';
          fill.style.width = clampPct(sigVal(getUiArg(ui, 'bind', 5))) + '%';
          fill.style.background = getUiArg(ui, 'fill', 4) ?? '#2563EB';
          fill.style.transition = 'width .4s linear';
          el.appendChild(fill);
        } else if (ui.widget === 'RING') {
          el = document.createElement('div');
          el.className = 'aion-node';
          el.style.pointerEvents = 'none';
          el.style.borderRadius = '50%';
          const thick = getUiArg(ui, 'thickness', 1) ?? 10;
          const track = getUiArg(ui, 'track', 2) ?? '#E2E8F0';
          const fillC = getUiArg(ui, 'fill', 3) ?? '#2563EB';
          const pct = clampPct(sigVal(getUiArg(ui, 'bind', 4)));
          el.style.background = 'conic-gradient(' + fillC + ' ' + (pct * 3.6) + 'deg, ' + track + ' 0)';
          const mask = 'radial-gradient(farthest-side, transparent calc(100% - ' + thick + 'px), #000 calc(100% - ' + thick + 'px))';
          el.style.webkitMask = mask;
          el.style.mask = mask;
        } else if (/\.(LineChart|AreaChart|BarChart|HorizontalBarChart|PieChart|DonutChart|GaugeChart|ScatterChart|RadarChart|SparklineChart)$/.test(ui.widget)) {
          const chartType = ui.widget.split('.').pop();
          const dataArg = getUiArg(ui, 'data', 2);
          const rawData = typeof dataArg === 'string' && (dataArg.startsWith('#S') || dataArg.startsWith('#C')) ? sigVal(dataArg) : dataArg;
          const items = Array.isArray(rawData) ? rawData : [];
          const bgHex = resolveColor(getUiArg(ui, 'bg', null), '#FFFFFF');
          const accent = resolveColor(getUiArg(ui, 'color', null), '#2563EB');
          const title = getUiArg(ui, 'title', null);
          const showTitle = getUiArg(ui, 'show_title', null) !== false && !!title;
          const showGrid = getUiArg(ui, 'show_grid', null) !== false;
          const showAxes = getUiArg(ui, 'show_axes', null) !== false;
          const showLabels = getUiArg(ui, 'show_labels', null) !== false;
          const showValues = getUiArg(ui, 'show_values', null) !== false;
          const showLegend = getUiArg(ui, 'show_legend', null) === true;
          const labelColor = resolveColor(getUiArg(ui, 'label_color', null), '#64748B');
          const labelSize = Number(getUiArg(ui, 'label_size', null) ?? 10);
          const palette = ['#2563EB', '#10B981', '#F59E0B', '#EF4444', '#8B5CF6', '#06B6D4', '#EC4899'];
          el = document.createElement('div');
          el.className = 'aion-node';
          el.style.borderRadius = '12px';
          el.style.background = bgHex;
          el.style.overflow = 'hidden';
          const cw = Math.max(80, Math.round(box.width || 320));
          const ch = Math.max(32, Math.round(box.height || 220));
          const cvs = document.createElement('canvas');
          cvs.style.position = 'absolute';
          cvs.style.left = '0';
          cvs.style.top = '0';
          cvs.style.width = cw + 'px';
          cvs.style.height = ch + 'px';
          const dpr = Math.min(window.devicePixelRatio || 1, 2);
          cvs.width = Math.round(cw * dpr);
          cvs.height = Math.round(ch * dpr);
          el.appendChild(cvs);
          const addTxt = (text, x, y, opts = {}) => {
            const s = document.createElement('span');
            s.className = 'aion-txt';
            s.textContent = String(text);
            s.style.position = 'absolute';
            s.style.left = Math.round(x) + 'px';
            s.style.top = Math.round(y) + 'px';
            s.style.fontSize = (opts.size ?? labelSize) + 'px';
            s.style.fontWeight = String(opts.weight ?? 400);
            s.style.color = opts.color ?? labelColor;
            s.style.whiteSpace = 'nowrap';
            s.style.pointerEvents = 'none';
            s.style.lineHeight = '1';
            if (opts.align === 'center') s.style.transform = 'translate(-50%, -50%)';
            else if (opts.align === 'right') s.style.transform = 'translate(-100%, -50%)';
            else if (opts.vcenter) s.style.transform = 'translateY(-50%)';
            el.appendChild(s);
          };
          const ctx = cvs.getContext('2d');
          if (ctx) {
            ctx.scale(dpr, dpr);
            ctx.fillStyle = bgHex;
            ctx.fillRect(0, 0, cw, ch);
            const padT = showTitle ? 32 : 16;
            const padB = showLabels ? 28 : 14;
            let padL = showAxes ? 42 : 14;
            const padR = 16;
            if (showTitle) {
              addTxt(title, 14, 10, { size: 13, weight: 600, color: '#0F172A' });
            }
            if ((chartType === 'LineChart' || chartType === 'AreaChart') && items.length > 0) {
              const ys = items.map(it => Number(it.y ?? it.value ?? 0));
              const maxY = Math.max(1, ...ys) * 1.1;
              const minY = Math.min(0, ...ys);
              if (showAxes) {
                const maxLblLen = Math.max(String(Math.round(maxY)).length, String(Math.round(minY)).length);
                padL = Math.max(40, Math.min(82, Math.round(maxLblLen * labelSize * 0.68 + 14)));
              }
              const pw = Math.max(20, cw - padL - padR), ph = Math.max(20, ch - padT - padB);
              const curved = getUiArg(ui, 'curved', null) !== false;
              const fillArea = chartType === 'AreaChart' ? true : (getUiArg(ui, 'fill', null) !== false);
              const showDots = getUiArg(ui, 'show_dots', null) !== false;
              for (let g = 0; g <= 4; g++) {
                const gy = padT + (ph * g) / 4;
                if (showGrid) {
                  ctx.strokeStyle = '#E2E8F0'; ctx.lineWidth = 1;
                  ctx.beginPath(); ctx.moveTo(padL, gy); ctx.lineTo(padL + pw, gy); ctx.stroke();
                }
                if (showAxes) {
                  addTxt(Math.round(maxY - ((maxY - minY) * g) / 4), padL - 6, gy, { align: 'right' });
                }
              }
              const pts = items.map((it, i) => ({
                x: padL + (items.length === 1 ? pw / 2 : (pw * i) / (items.length - 1)),
                y: padT + ph - ((Number(it.y ?? it.value ?? 0) - minY) / Math.max(0.001, maxY - minY)) * ph,
                label: String(it.label ?? i)
              }));
              const trace = () => {
                ctx.beginPath(); ctx.moveTo(pts[0].x, pts[0].y);
                for (let i = 1; i < pts.length; i++) {
                  if (curved) {
                    const mx = (pts[i - 1].x + pts[i].x) / 2;
                    ctx.bezierCurveTo(mx, pts[i - 1].y, mx, pts[i].y, pts[i].x, pts[i].y);
                  } else ctx.lineTo(pts[i].x, pts[i].y);
                }
              };
              if (fillArea) {
                trace(); ctx.lineTo(pts[pts.length - 1].x, padT + ph); ctx.lineTo(pts[0].x, padT + ph); ctx.closePath();
                const grad = ctx.createLinearGradient(0, padT, 0, padT + ph);
                grad.addColorStop(0, accent + (chartType === 'AreaChart' ? '66' : '44')); grad.addColorStop(1, accent + '05');
                ctx.fillStyle = grad; ctx.fill();
              }
              trace(); ctx.strokeStyle = accent; ctx.lineWidth = 2.5; ctx.stroke();
              pts.forEach(p => {
                if (showDots) {
                  ctx.beginPath(); ctx.arc(p.x, p.y, 4, 0, Math.PI * 2);
                  ctx.fillStyle = '#FFFFFF'; ctx.fill();
                  ctx.strokeStyle = accent; ctx.lineWidth = 2; ctx.stroke();
                }
                if (showLabels) {
                  addTxt(p.label, p.x, padT + ph + 13, { align: 'center' });
                }
              });
            } else if (chartType === 'SparklineChart' && items.length > 0) {
              const ys = items.map(it => typeof it === 'number' ? it : Number(it.y ?? it.value ?? 0));
              const maxY = Math.max(...ys), minY = Math.min(...ys);
              const span = Math.max(0.001, maxY - minY);
              const sp = 6, spw = Math.max(10, cw - sp * 2), sph = Math.max(10, ch - sp * 2);
              const curved = getUiArg(ui, 'curved', null) !== false;
              const fillArea = getUiArg(ui, 'fill', null) !== false;
              const pts = ys.map((v, i) => ({
                x: sp + (ys.length === 1 ? spw / 2 : (spw * i) / (ys.length - 1)),
                y: sp + sph - ((v - minY) / span) * sph
              }));
              const trace = () => {
                ctx.beginPath(); ctx.moveTo(pts[0].x, pts[0].y);
                for (let i = 1; i < pts.length; i++) {
                  if (curved) {
                    const mx = (pts[i - 1].x + pts[i].x) / 2;
                    ctx.bezierCurveTo(mx, pts[i - 1].y, mx, pts[i].y, pts[i].x, pts[i].y);
                  } else ctx.lineTo(pts[i].x, pts[i].y);
                }
              };
              if (fillArea && pts.length > 1) {
                trace(); ctx.lineTo(pts[pts.length - 1].x, sp + sph); ctx.lineTo(pts[0].x, sp + sph); ctx.closePath();
                const grad = ctx.createLinearGradient(0, sp, 0, sp + sph);
                grad.addColorStop(0, accent + '44'); grad.addColorStop(1, accent + '00');
                ctx.fillStyle = grad; ctx.fill();
              }
              trace(); ctx.strokeStyle = accent; ctx.lineWidth = 2; ctx.stroke();
            } else if (chartType === 'BarChart' && items.length > 0) {
              const vals = items.map(it => Number(it.value ?? it.y ?? 0));
              const maxV = Math.max(1, ...vals) * 1.15;
              if (showAxes) {
                const maxLblLen = String(Math.round(maxV)).length;
                padL = Math.max(40, Math.min(82, Math.round(maxLblLen * labelSize * 0.68 + 14)));
              }
              const pw = Math.max(20, cw - padL - padR), ph = Math.max(20, ch - padT - padB);
              const barR = Number(getUiArg(ui, 'radius', null) ?? 6);
              for (let g = 0; g <= 4; g++) {
                const gy = padT + (ph * g) / 4;
                if (showGrid) {
                  ctx.strokeStyle = '#E2E8F0'; ctx.lineWidth = 1;
                  ctx.beginPath(); ctx.moveTo(padL, gy); ctx.lineTo(padL + pw, gy); ctx.stroke();
                }
                if (showAxes) {
                  addTxt(Math.round(maxV - (maxV * g) / 4), padL - 6, gy, { align: 'right' });
                }
              }
              const slot = pw / items.length;
              const bw = Math.min(Number(getUiArg(ui, 'bar_width', null) ?? slot * 0.56), slot * 0.8);
              items.forEach((it, i) => {
                const v = Number(it.value ?? it.y ?? 0);
                const bh = Math.max(2, (v / maxV) * ph);
                const bx = padL + slot * i + (slot - bw) / 2;
                const by = padT + ph - bh;
                ctx.fillStyle = resolveColor(it.color, palette[i % palette.length]);
                ctx.beginPath(); ctx.roundRect(bx, by, bw, bh, [barR, barR, 0, 0]); ctx.fill();
                if (showLabels) {
                  addTxt(String(it.label ?? i), bx + bw / 2, padT + ph + 13, { align: 'center' });
                }
                if (showValues) {
                  addTxt(String(v), bx + bw / 2, by - 9, { align: 'center', weight: 600, color: '#0F172A' });
                }
              });
            } else if (chartType === 'HorizontalBarChart' && items.length > 0) {
              const vals = items.map(it => Number(it.value ?? it.y ?? 0));
              const maxV = Math.max(1, ...vals) * 1.15;
              const barR = Number(getUiArg(ui, 'radius', null) ?? 6);
              const hPadL = showLabels ? 72 : 14, hPadR = showValues ? 40 : 16;
              const hpw = Math.max(20, cw - hPadL - hPadR), ph = Math.max(20, ch - padT - 14);
              if (showGrid) {
                ctx.strokeStyle = '#E2E8F0'; ctx.lineWidth = 1;
                for (let g = 0; g <= 4; g++) {
                  const gx = hPadL + (hpw * g) / 4;
                  ctx.beginPath(); ctx.moveTo(gx, padT); ctx.lineTo(gx, padT + ph); ctx.stroke();
                }
              }
              const slot = ph / items.length;
              const bh = Math.min(Number(getUiArg(ui, 'bar_height', null) ?? slot * 0.58), slot * 0.82);
              items.forEach((it, i) => {
                const v = Number(it.value ?? it.y ?? 0);
                const bw = Math.max(2, (v / maxV) * hpw);
                const by = padT + slot * i + (slot - bh) / 2;
                ctx.fillStyle = resolveColor(it.color, palette[i % palette.length]);
                ctx.beginPath(); ctx.roundRect(hPadL, by, bw, bh, [0, barR, barR, 0]); ctx.fill();
                if (showLabels) {
                  addTxt(String(it.label ?? i), hPadL - 8, by + bh / 2, { align: 'right' });
                }
                if (showValues) {
                  addTxt(String(v), hPadL + bw + 6, by + bh / 2, { vcenter: true, weight: 600, color: '#0F172A' });
                }
              });
            } else if ((chartType === 'PieChart' || chartType === 'DonutChart') && items.length > 0) {
              const pw = Math.max(20, cw - 32), ph = Math.max(20, ch - padT - 16);
              const total = Math.max(0.001, items.reduce((s, it) => s + Math.max(0, Number(it.value ?? 0)), 0));
              const donut = chartType === 'DonutChart' || getUiArg(ui, 'donut', null) === true;
              const cx = showLegend ? cw * 0.36 : cw / 2, cy = padT + ph / 2 + 2;
              const r = Math.max(24, Math.min(showLegend ? cw * 0.3 : pw, ph) * 0.44);
              let ang = -Math.PI / 2;
              items.forEach((it, i) => {
                const v = Math.max(0, Number(it.value ?? 0));
                const slice = (v / total) * Math.PI * 2;
                ctx.beginPath(); ctx.moveTo(cx, cy); ctx.arc(cx, cy, r, ang, ang + slice); ctx.closePath();
                ctx.fillStyle = resolveColor(it.color, palette[i % palette.length]); ctx.fill();
                if (showLabels && slice > 0.25) {
                  const mid = ang + slice / 2;
                  const lr = donut ? r * 0.74 : r * 0.62;
                  addTxt(Math.round((v / total) * 100) + '%', cx + Math.cos(mid) * lr, cy + Math.sin(mid) * lr, { align: 'center', size: 11, weight: 600, color: '#FFFFFF' });
                }
                ang += slice;
              });
              if (donut) {
                ctx.beginPath(); ctx.arc(cx, cy, r * 0.52, 0, Math.PI * 2);
                ctx.fillStyle = bgHex; ctx.fill();
                const centerText = getUiArg(ui, 'center_text', null);
                if (showValues && (centerText || chartType === 'DonutChart')) {
                  addTxt(String(centerText ?? Math.round(total)), cx, cy, { align: 'center', size: 14, weight: 700, color: '#0F172A' });
                }
              }
              if (showLegend) {
                const lx = cw * 0.68, lyStart = padT + 14;
                items.forEach((it, i) => {
                  const ly = lyStart + i * 20;
                  ctx.fillStyle = resolveColor(it.color, palette[i % palette.length]);
                  ctx.fillRect(lx, ly - 5, 10, 10);
                  addTxt(String(it.label ?? i), lx + 15, ly, { vcenter: true, size: 11, color: '#334155' });
                });
              }
            } else if (chartType === 'GaugeChart') {
              const pw = Math.max(20, cw - 32), ph = Math.max(20, ch - padT - padB);
              const rawVal = getUiArg(ui, 'value', 2);
              const valNum = Number(typeof rawVal === 'string' && (rawVal.startsWith('#S') || rawVal.startsWith('#C')) ? sigVal(rawVal) : (rawVal ?? 0));
              const maxV = Math.max(0.001, Number(getUiArg(ui, 'max', null) ?? 100));
              const pct = Math.max(0, Math.min(1, valNum / maxV));
              const trackCol = resolveColor(getUiArg(ui, 'track', null), '#E2E8F0');
              const unit = String(getUiArg(ui, 'unit', null) ?? '%');
              const cx = cw / 2, cy = padT + ph * 0.82;
              const r = Math.max(28, Math.min(pw * 0.45, ph * 0.72));
              const lw = Math.max(10, r * 0.2);
              ctx.lineCap = 'round';
              ctx.beginPath(); ctx.arc(cx, cy, r, Math.PI, Math.PI * 2);
              ctx.strokeStyle = trackCol; ctx.lineWidth = lw; ctx.stroke();
              if (pct > 0) {
                ctx.beginPath(); ctx.arc(cx, cy, r, Math.PI, Math.PI + Math.PI * pct);
                ctx.strokeStyle = accent; ctx.lineWidth = lw; ctx.stroke();
              }
              if (showValues) {
                addTxt(Math.round(valNum) + unit, cx, cy - 16, { align: 'center', size: 22, weight: 700, color: '#0F172A' });
              }
              if (showLabels) {
                addTxt('0', cx - r, cy + 14, { align: 'center' });
                addTxt(String(Math.round(maxV)), cx + r, cy + 14, { align: 'center' });
              }
            } else if (chartType === 'ScatterChart' && items.length > 0) {
              const xs = items.map(it => Number(it.x ?? 0)), ys = items.map(it => Number(it.y ?? 0));
              const maxX = Math.max(1, ...xs) * 1.1, maxY = Math.max(1, ...ys) * 1.1;
              if (showAxes) {
                padL = Math.max(40, Math.min(82, Math.round(String(Math.round(maxY)).length * labelSize * 0.68 + 14)));
              }
              const pw = Math.max(20, cw - padL - padR), ph = Math.max(20, ch - padT - padB);
              const dr = Number(getUiArg(ui, 'dot_radius', null) ?? 6);
              for (let g = 0; g <= 4; g++) {
                const gy = padT + (ph * g) / 4;
                if (showGrid) {
                  ctx.strokeStyle = '#E2E8F0'; ctx.lineWidth = 1;
                  ctx.beginPath(); ctx.moveTo(padL, gy); ctx.lineTo(padL + pw, gy); ctx.stroke();
                }
                if (showAxes) {
                  addTxt(Math.round(maxY - (maxY * g) / 4), padL - 6, gy, { align: 'right' });
                }
              }
              items.forEach((it, i) => {
                const px = padL + (Number(it.x ?? 0) / maxX) * pw;
                const py = padT + ph - (Number(it.y ?? 0) / maxY) * ph;
                const pr = Number(it.r ?? it.size ?? dr);
                ctx.beginPath(); ctx.arc(px, py, pr, 0, Math.PI * 2);
                ctx.fillStyle = resolveColor(it.color, accent); ctx.fill();
                if (showLabels && it.label) {
                  addTxt(String(it.label), px, py - pr - 7, { align: 'center' });
                }
              });
            } else if (chartType === 'RadarChart' && items.length >= 3) {
              const pw = Math.max(20, cw - 32), ph = Math.max(20, ch - padT - 16);
              const cx = cw / 2, cy = padT + ph / 2 + 2;
              const r = Math.max(24, Math.min(pw, ph) * 0.40);
              const ticks = Math.max(2, Number(getUiArg(ui, 'ticks', null) ?? 4));
              const maxV = Math.max(1, ...items.map(it => Number(it.value ?? 0)));
              const n = items.length;
              for (let t = 1; t <= ticks; t++) {
                ctx.beginPath();
                for (let i = 0; i < n; i++) {
                  const a = -Math.PI / 2 + (Math.PI * 2 * i) / n;
                  const rr = (r * t) / ticks;
                  const x = cx + Math.cos(a) * rr, y = cy + Math.sin(a) * rr;
                  if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
                }
                ctx.closePath(); ctx.strokeStyle = '#E2E8F0'; ctx.lineWidth = 1; ctx.stroke();
              }
              ctx.beginPath();
              items.forEach((it, i) => {
                const a = -Math.PI / 2 + (Math.PI * 2 * i) / n;
                const rr = (Number(it.value ?? 0) / maxV) * r;
                const x = cx + Math.cos(a) * rr, y = cy + Math.sin(a) * rr;
                if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
              });
              ctx.closePath(); ctx.fillStyle = accent + '33'; ctx.fill();
              ctx.strokeStyle = accent; ctx.lineWidth = 2; ctx.stroke();
              if (showLabels) {
                items.forEach((it, i) => {
                  const a = -Math.PI / 2 + (Math.PI * 2 * i) / n;
                  addTxt(String(it.label ?? i), cx + Math.cos(a) * (r + 14), cy + Math.sin(a) * (r + 14), { align: 'center' });
                });
              }
            }
          }
        } else if (ui.widget === 'TXT') {
          el = document.createElement('span');
          el.className = 'aion-node aion-txt';
          el.style.fontSize = (getUiArg(ui, 'size', 0) ?? 16) + 'px';
          el.style.fontWeight = String(getUiArg(ui, 'weight', 1) ?? 400);
          el.style.color = resolveColor(getUiArg(ui, 'color', 2), '#0F172A');
          applyTxtStyle(el, ui);
          if (ui.body?.body_kind === 'text') {
            el.dataset.template = ui.body.value.template;
            el.textContent = resolveText(ui.body.value.template, null);
          }
        } else {
          el = document.createElement('div');
          el.className = 'aion-node';
          const isScrollFlex = ui.widget === 'FLEX' && hasUiFlag(ui, 'scroll');
          const isStaticScrollList = ui.widget === 'LIST' && !hasUiFlag(ui, 'noscroll') && !getDynamicListSig(ui);
          el.style.pointerEvents = (ui.widget === 'LIST' || ui.widget === 'MODAL' || isScrollFlex) ? 'auto' : 'none';
          if (ui.widget === 'NAV') el.setAttribute('role', 'navigation');
          if (ui.widget === 'MODAL') {
            el.setAttribute('role', 'dialog');
            el.setAttribute('aria-modal', 'true');
            el.tabIndex = -1;
            el.addEventListener('keydown', (e) => {
              if (e.key !== 'Tab') return;
              const focusables = el.querySelectorAll('button, input, select, textarea, [tabindex]:not([tabindex="-1"])');
              if (!focusables.length) return;
              const first = focusables[0];
              const last = focusables[focusables.length - 1];
              if (e.shiftKey && document.activeElement === first) {
                e.preventDefault();
                last.focus();
              } else if (!e.shiftKey && document.activeElement === last) {
                e.preventDefault();
                first.focus();
              }
            });
            el.style.background = 'rgba(15,23,42,.55)';
          }
          if (ui.widget === 'FLEX') {
            const fBg = resolveColor(getUiArg(ui, 'bg', null), null);
            const fR = getUiArg(ui, 'r', null);
            const fBorder = getUiArg(ui, 'border', null);
            if (fBg) el.style.background = fBg;
            if (fR !== undefined) el.style.borderRadius = fR + 'px';
            if (fBorder) applyBorderStyle(el, fBorder);
            applyShadowStyle(el, getUiArg(ui, 'shadow', null));
            if (isScrollFlex) {
              const fDir = getUiArg(ui, 'dir', null);
              if (fDir === 'h' || fDir === 'row') {
                el.style.overflowX = 'auto';
                el.style.overflowY = 'hidden';
              } else {
                el.style.overflowY = 'auto';
                el.style.overflowX = 'hidden';
              }
              scrollContainers.add(id);
            }
          }
          const rootBg = ui.widget === 'ROOT' ? resolveColor(getUiArg(ui, 'bg', 4), null) : null;
          if (rootBg) el.style.background = rootBg;
          const navBg = ui.widget === 'NAV' ? resolveColor(getUiArg(ui, 'bg', 2), null) : null;
          if (navBg) el.style.background = navBg;
          if (ui.widget === 'LIST') {
            el.style.overflow = hasUiFlag(ui, 'noscroll') ? 'hidden' : 'auto';
            const listSig = getDynamicListSig(ui);
            if (listSig) {
              const isDesk = currentViewport === 'desktop';
              const lDir = getUiArg(ui, 'dir', 0);
              const lCols = getUiArg(ui, isDesk ? 'cols_desktop' : 'cols_mobile', null) ?? getUiArg(ui, 'cols', null);
              const isGrid = Boolean(lCols && Number(lCols) > 0);
              const cols = isGrid ? Math.max(1, Number(lCols)) : 1;
              const isWrap = !isGrid && Boolean(getUiArg(ui, 'wrap', null));
              const isSnap = Boolean(getUiArg(ui, 'snap', null));
              const hasEndReached = (ui.events || []).some(ev => ev.event === 'end_reached');
              const isRow = !isGrid && (lDir === 'h' || lDir === 'row');
              const gapPx = Number(getUiArg(ui, 'gap', 1) ?? 8);
              const items = Array.isArray(signals[listSig]) ? signals[listSig] : [];
              const tplId = ui.body?.body_kind === 'children' ? ui.body.value[0] : null;
              if (isSnap) el.style.scrollSnapType = isRow ? 'x mandatory' : 'y mandatory';
              if (tplId) {
                const swipeStart = getUiArg(ui, 'swipe_start', null);
                const swipeEnd = getUiArg(ui, 'swipe_end', null);
                const swipeable = !isRow && !isWrap && (swipeStart || swipeEnd);
                const tplNode = nodeMap[tplId];
                const tplUi = tplNode?.kind?.ui;
                const tplBox = bundle.layout.boxes[tplId];
                let rawItemSize = isRow
                  ? Number(getUiArg(tplUi, 'w', null) ?? tplBox?.width ?? 0)
                  : Number(getUiArg(tplUi, 'h', null) ?? tplBox?.height ?? 0);
                const listVp = isRow ? box.width : box.height;
                if (rawItemSize <= 0 && listVp > 0 && items.length > 50 && !hasUiFlag(ui, 'noscroll') && !isWrap) {
                  const probe = renderDynamicNode(tplId, nodeMap, { item: items[0], index: 0 });
                  if (probe) {
                    probe.style.visibility = 'hidden';
                    probe.style.position = 'absolute';
                    probe.style.pointerEvents = 'none';
                    el.appendChild(probe);
                    rawItemSize = isRow ? probe.offsetWidth : probe.offsetHeight;
                    probe.remove();
                  }
                }
                const stride = rawItemSize > 0 ? (rawItemSize + gapPx) : 0;
                const totalRows = Math.ceil(items.length / cols);
                const overscan = 3;
                const visibleRows = stride > 0 ? Math.max(1, Math.ceil(listVp / stride)) : totalRows;
                const shouldVirtualize = !hasUiFlag(ui, 'noscroll') && !isWrap && stride > 0 && listVp > 0 && totalRows > (visibleRows + overscan * 2);

                const applyItemsLayout = (target) => {
                  if (isGrid) {
                    target.style.display = 'grid';
                    target.style.gridTemplateColumns = `repeat(${cols}, minmax(0, 1fr))`;
                    target.style.alignContent = 'start';
                  } else {
                    target.style.display = 'flex';
                    target.style.flexDirection = isRow ? 'row' : 'column';
                    target.style.alignItems = isWrap ? 'flex-start' : 'stretch';
                    if (isWrap) {
                      target.style.flexWrap = 'wrap';
                      target.style.alignContent = 'flex-start';
                    }
                  }
                  target.style.gap = gapPx + 'px';
                };

                let endReachedFiredForLen = -1;
                const checkEndReached = () => {
                  if (!hasEndReached) return;
                  const pos = isRow ? el.scrollLeft : el.scrollTop;
                  const client = isRow ? el.clientWidth : el.clientHeight;
                  const total = isRow ? el.scrollWidth : el.scrollHeight;
                  const threshold = Math.max(80, stride || 120);
                  if (total > client && pos + client >= total - threshold) {
                    if (endReachedFiredForLen !== items.length) {
                      endReachedFiredForLen = items.length;
                      runNodeEvent(ui, 'end_reached', null);
                    }
                  } else if (pos + client < total - threshold * 1.5) {
                    endReachedFiredForLen = -1;
                  }
                };

                if (shouldVirtualize) {
                  el.style.display = 'block';
                  el.dataset.virtual = 'true';
                  const totalExtent = Math.max(0, totalRows * stride - gapPx);
                  const spacer = document.createElement('div');
                  spacer.style.position = 'relative';
                  spacer.style.width = isRow ? (totalExtent + 'px') : '100%';
                  spacer.style.height = isRow ? '100%' : (totalExtent + 'px');
                  const winEl = document.createElement('div');
                  winEl.style.position = 'absolute';
                  if (isRow) {
                    winEl.style.top = '0';
                    winEl.style.bottom = '0';
                  } else {
                    winEl.style.left = '0';
                    winEl.style.right = '0';
                  }
                  applyItemsLayout(winEl);
                  spacer.appendChild(winEl);
                  el.appendChild(spacer);

                  window.__aionListScroll = window.__aionListScroll || {};
                  const savedScroll = Math.min(window.__aionListScroll[id] || 0, Math.max(0, totalExtent - listVp));
                  let lastFirst = -1, lastLast = -1, rafId = 0;
                  const rowCache = new Map();
                  const buildRowEl = (index) => {
                    const item = items[index];
                    const rowEl = renderDynamicNode(tplId, nodeMap, { item, index });
                    if (!rowEl) return null;
                    if (rowEl) rowEl.dataset.aionIdx = String(index);
                    if (isSnap) rowEl.style.scrollSnapAlign = 'start';
                    return swipeable
                      ? wrapSwipeRow(rowEl, swipeStart, swipeEnd, nodeMap, { item, index })
                      : rowEl;
                  };
                  const renderWindow = (scrollPos) => {
                    const firstRow = Math.max(0, Math.floor(scrollPos / stride) - overscan);
                    const lastRow = Math.min(totalRows - 1, Math.ceil((scrollPos + listVp) / stride) + overscan);
                    if (firstRow === lastFirst && lastRow === lastLast) return;
                    const prevStart = lastFirst >= 0 ? lastFirst * cols : -1;
                    const prevEnd = lastLast >= 0 ? Math.min(items.length - 1, (lastLast + 1) * cols - 1) : -1;
                    lastFirst = firstRow;
                    lastLast = lastRow;
                    if (isRow) winEl.style.left = (firstRow * stride) + 'px';
                    else winEl.style.top = (firstRow * stride) + 'px';
                    const startIdx = firstRow * cols;
                    const endIdx = Math.min(items.length - 1, (lastRow + 1) * cols - 1);
                    if (prevStart < 0 || startIdx > prevEnd || endIdx < prevStart) {
                      rowCache.clear();
                      const frag = document.createDocumentFragment();
                      for (let index = startIdx; index <= endIdx; index++) {
                        const node = buildRowEl(index);
                        if (node) { rowCache.set(index, node); frag.appendChild(node); }
                      }
                      winEl.replaceChildren(frag);
                      return;
                    }
                    for (let index = prevStart; index < startIdx; index++) {
                      const node = rowCache.get(index);
                      if (node) { node.remove(); rowCache.delete(index); }
                    }
                    for (let index = endIdx + 1; index <= prevEnd; index++) {
                      const node = rowCache.get(index);
                      if (node) { node.remove(); rowCache.delete(index); }
                    }
                    if (startIdx < prevStart) {
                      const preFrag = document.createDocumentFragment();
                      for (let index = startIdx; index < prevStart; index++) {
                        const node = buildRowEl(index);
                        if (node) { rowCache.set(index, node); preFrag.appendChild(node); }
                      }
                      winEl.insertBefore(preFrag, winEl.firstChild);
                    }
                    if (endIdx > prevEnd) {
                      const postFrag = document.createDocumentFragment();
                      for (let index = prevEnd + 1; index <= endIdx; index++) {
                        const node = buildRowEl(index);
                        if (node) { rowCache.set(index, node); postFrag.appendChild(node); }
                      }
                      winEl.appendChild(postFrag);
                    }
                  };
                  renderWindow(savedScroll);
                  el.addEventListener('scroll', () => {
                    const pos = isRow ? el.scrollLeft : el.scrollTop;
                    window.__aionListScroll[id] = pos;
                    checkEndReached();
                    if (!rafId) {
                      rafId = requestAnimationFrame(() => {
                        rafId = 0;
                        renderWindow(isRow ? el.scrollLeft : el.scrollTop);
                      });
                    }
                  }, { passive: true });
                  if (savedScroll > 0) {
                    queueMicrotask(() => {
                      if (isRow) el.scrollLeft = savedScroll;
                      else el.scrollTop = savedScroll;
                    });
                  }
                } else {
                  applyItemsLayout(el);
                  items.forEach((item, index) => {
                    const rowEl = renderDynamicNode(tplId, nodeMap, { item, index });
                    if (!rowEl) return;
                    rowEl.dataset.aionIdx = String(index);
                    rowEl.style.contentVisibility = 'auto';
                    if (isSnap) rowEl.style.scrollSnapAlign = 'start';
                    el.appendChild(swipeable
                      ? wrapSwipeRow(rowEl, swipeStart, swipeEnd, nodeMap, { item, index })
                      : rowEl);
                  });
                  if (hasEndReached) {
                    el.addEventListener('scroll', checkEndReached, { passive: true });
                  }
                }
                if (items.length > 0) {
                  el.setAttribute('role', 'listbox');
                  el.tabIndex = 0;
                  el.dataset.aionId = id;
                  el.style.outline = 'none';
                  window.__aionListActive = window.__aionListActive || {};
                  const highlightActive = (idx) => {
                    const container = el.dataset.virtual === 'true' ? el.querySelector('div > div') : el;
                    if (!container) return;
                    for (const ch of container.children) {
                      const match = ch.dataset && Number(ch.dataset.aionIdx) === idx;
                      ch.style.outline = match ? '2px solid var(--aion-focus-ring, #2563EB)' : '';
                      ch.style.outlineOffset = match ? '-2px' : '';
                      if (match) ch.setAttribute('aria-selected', 'true');
                      else ch.removeAttribute('aria-selected');
                    }
                  };
                  if (typeof window.__aionListActive[id] === 'number') {
                    highlightActive(Math.min(items.length - 1, Math.max(0, window.__aionListActive[id])));
                  }
                  el.addEventListener('keydown', (e) => {
                    if (e.target && e.target !== el && ['INPUT', 'TEXTAREA', 'SELECT'].includes(e.target.tagName)) return;
                    if (!['ArrowDown', 'ArrowUp', 'Home', 'End', 'Enter'].includes(e.key)) return;
                    const step = isGrid ? cols : 1;
                    let cur = typeof window.__aionListActive[id] === 'number' ? window.__aionListActive[id] : -1;
                    if (e.key === 'ArrowDown') cur = Math.min(items.length - 1, cur + step);
                    else if (e.key === 'ArrowUp') cur = Math.max(0, cur <= 0 ? 0 : cur - step);
                    else if (e.key === 'Home') cur = 0;
                    else if (e.key === 'End') cur = items.length - 1;
                    else if (e.key === 'Enter' && cur >= 0 && cur < items.length) {
                      const tplNodeObj = nodeMap[tplId];
                      if (tplNodeObj && (tplNodeObj.events || []).some(ev => ev.event === 'tap')) {
                        e.preventDefault();
                        runNodeEvent(tplNodeObj, 'tap', { item: items[cur], index: cur });
                      }
                      return;
                    }
                    e.preventDefault();
                    window.__aionListActive[id] = cur;
                    if (stride > 0) {
                      const rowIdx = Math.floor(cur / cols);
                      const rowPos = rowIdx * stride;
                      const pos = isRow ? el.scrollLeft : el.scrollTop;
                      const vpSize = isRow ? el.clientWidth : el.clientHeight;
                      if (rowPos < pos) {
                        if (isRow) el.scrollLeft = rowPos; else el.scrollTop = rowPos;
                      } else if (rowPos + stride > pos + vpSize) {
                        const target = Math.max(0, rowPos + stride - vpSize);
                        if (isRow) el.scrollLeft = target; else el.scrollTop = target;
                      }
                    }
                    highlightActive(cur);
                  });
                }
              }
            } else if (isStaticScrollList) {
              scrollContainers.add(id);
            }
          }
        }

        const scrollAnc = findScrollAncestor(id);
        if (scrollAnc) {
          const sBox = bundle.layout.boxes[scrollAnc];
          el.style.left = (box.x - sBox.x) + 'px';
          el.style.top = (box.y - sBox.y) + 'px';
          el.style.width = box.width + 'px';
          el.style.height = box.height + 'px';
          elMap[scrollAnc].appendChild(el);
        } else {
          el.style.left = box.x + 'px';
          el.style.top = box.y + 'px';
          el.style.width = box.width + 'px';
          el.style.height = box.height + 'px';
          stage.appendChild(el);
        }
        elMap[id] = el;
      }
      updateSignalsUI();
      if (focusSnapshot) {
        const restoreEl = stage.querySelector('[data-aion-id="' + focusSnapshot.id + '"]');
        if (restoreEl && typeof restoreEl.focus === 'function') {
          restoreEl.focus({ preventScroll: true });
          if (focusSnapshot.start !== null && typeof restoreEl.setSelectionRange === 'function') {
            try { restoreEl.setSelectionRange(focusSnapshot.start, focusSnapshot.end ?? focusSnapshot.start); } catch (_) {}
          }
        }
      }
    }

    async function loadViewport(vp, resetSignals) {
      currentViewport = vp;
      document.getElementById('btn-mobile').classList.toggle('active', vp === 'mobile');
      document.getElementById('btn-desktop').classList.toggle('active', vp === 'desktop');
      const resp = await fetch('/__aion/bundle.json?viewport=' + vp);
      bundle = await resp.json();
      const isInitialLoad = Object.keys(signals).length === 0;
      if (resetSignals || isInitialLoad) {
        signals = { ...bundle.signals };
        syncPersistedSignals(isInitialLoad && !resetSignals, resetSignals && !isInitialLoad);
      } else {
        // Hot Reload: preserve existing #S values and only add newly declared signals.
        for (const [k, v] of Object.entries(bundle.signals)) {
          if (!(k in signals)) signals[k] = v;
        }
        syncPersistedSignals(false, false);
      }
      document.getElementById('proto-view').textContent = bundle.proto;
      document.getElementById('status-badge').textContent =
        'rev #' + bundle.revision + ' · ' +
        (bundle.overflows.length === 0 ? 'Layout OK' : (bundle.overflows.length + ' overflow(s)'));
      showErrorOverlay(bundle.last_error);
      startTicks();
      renderStage();
      if (!didInitRoot || resetSignals) {
        didInitRoot = true;
        const inactiveScreens = new Set();
        for (const n of bundle.program.nodes) {
          if (n.kind?.node_type === 'ui' && n.kind.widget === 'ROUTER' && n.kind.body?.body_kind === 'children') {
            for (const cid of (n.kind.body.value || [])) {
              if (activeScreens[n.id] && activeScreens[n.id] !== cid) inactiveScreens.add(cid);
            }
          }
        }
        for (const n of bundle.program.nodes) {
          if (n.kind?.node_type === 'ui' && !inactiveScreens.has(n.id)) runNodeEvent(n.kind, 'init', null);
        }
      }
    }

    function truthy(v) { return !(v === false || v === null || v === undefined || v === 0 || v === '' || v === 'false'); }
    function clampPct(v) { const n = Number(v) || 0; return Math.max(0, Math.min(100, n)); }
    function aionFmtTime(sec) {
      const s = Math.max(0, Math.floor(Number(sec) || 0));
      const h = Math.floor(s / 3600), m = Math.floor((s % 3600) / 60), r = s % 60;
      const p = n => String(n).padStart(2, '0');
      return h > 0 ? (p(h) + ':' + p(m) + ':' + p(r)) : (p(m) + ':' + p(r));
    }
    function aionFmtMoney(val, sym) {
      const n = Number(val) || 0;
      const s = sym !== undefined && sym !== null ? String(sym) : '$';
      return s + n.toLocaleString('en-US', { minimumFractionDigits: 2, maximumFractionDigits: 2 });
    }
    function aionFmtDate(raw, fmt) {
      const s = String(raw ?? '').trim();
      if (!s) return '';
      const f = (fmt !== undefined && fmt !== null && String(fmt)) ? String(fmt) : 'YYYY-MM-DD HH:mm';
      const iso = /^(\d{4})-(\d{2})-(\d{2})(?:[T ](\d{2}):(\d{2})(?::(\d{2}))?)?/.exec(s);
      if (iso) {
        return f
          .replaceAll('YYYY', iso[1])
          .replaceAll('MM', iso[2])
          .replaceAll('DD', iso[3])
          .replaceAll('HH', iso[4] || '00')
          .replaceAll('mm', iso[5] || '00')
          .replaceAll('ss', iso[6] || '00');
      }
      const d = new Date(isNaN(Number(s)) ? s : Number(s));
      if (isNaN(d.getTime())) return s;
      const p = n => String(n).padStart(2, '0');
      return f
        .replaceAll('YYYY', String(d.getUTCFullYear()))
        .replaceAll('MM', p(d.getUTCMonth() + 1))
        .replaceAll('DD', p(d.getUTCDate()))
        .replaceAll('HH', p(d.getUTCHours()))
        .replaceAll('mm', p(d.getUTCMinutes()))
        .replaceAll('ss', p(d.getUTCSeconds()));
    }
    function aionClipboard(text) {
      const s = String(text ?? '');
      try {
        if (navigator.clipboard && navigator.clipboard.writeText) {
          navigator.clipboard.writeText(s).catch(() => {});
          return;
        }
      } catch (_) {}
      try {
        const ta = document.createElement('textarea');
        ta.value = s;
        ta.style.position = 'fixed';
        ta.style.opacity = '0';
        document.body.appendChild(ta);
        ta.select();
        document.execCommand('copy');
        document.body.removeChild(ta);
      } catch (_) {}
    }
    function aionSum(arr, field) {
      if (!Array.isArray(arr)) return 0;
      return arr.reduce((acc, el) => acc + (Number(field && el && typeof el === 'object' ? el[field] : el) || 0), 0);
    }
    const sigVal = (id) => (typeof wasmApp !== 'undefined' && wasmApp) ? currentSignals()[id] : signals[id];

    function aionBeep() {
      try {
        const C = window.AudioContext || window.webkitAudioContext;
        const ctx = new C();
        [0, 0.25, 0.5].forEach(t => {
          const o = ctx.createOscillator();
          const g = ctx.createGain();
          o.type = 'square';
          o.frequency.value = 880;
          g.gain.value = 0.15;
          o.connect(g); g.connect(ctx.destination);
          o.start(ctx.currentTime + t);
          o.stop(ctx.currentTime + t + 0.16);
        });
      } catch (_) {}
      try { if (navigator.vibrate) navigator.vibrate([200, 100, 200]); } catch (_) {}
    }

    function aionNotify(title, body) {
      const fallback = () => showToast(title + (body ? ': ' + body : ''));
      try {
        if (!('Notification' in window)) return fallback();
        if (Notification.permission === 'granted') { new Notification(title, { body }); }
        else if (Notification.permission !== 'denied') {
          Notification.requestPermission().then(p => { if (p === 'granted') new Notification(title, { body }); else fallback(); });
        } else fallback();
      } catch (_) { fallback(); }
    }

    function startTicks() {
      (window.__aionTimers || []).forEach(clearInterval);
      window.__aionTimers = [];
      for (const n of bundle.program.nodes) {
        const ui = n.kind;
        if (ui?.node_type !== 'ui') continue;
        const evs = new Set((ui.events || []).map(e => e.event).filter(e => /^tick\d*$/.test(e)));
        for (const evName of evs) {
          const ms = evName === 'tick' ? 1000 : Math.max(50, parseInt(evName.slice(4), 10) || 1000);
          window.__aionTimers.push(setInterval(async () => {
            window.__aionTicking = true;
            try { await runNodeEvent(ui, evName, null); } finally { window.__aionTicking = false; }
          }, ms));
        }
      }
    }

    async function triggerHotReload() {
      await fetch('/__aion/reload', { method: 'POST' });
    }

    async function triggerHotRestart() {
      await fetch('/__aion/restart', { method: 'POST' });
    }

    async function triggerShutdown() {
      try { await fetch('/__aion/shutdown', { method: 'POST' }); } catch (_) {}
      document.getElementById('status-badge').textContent = 'Servidor detenido';
      showToast('⏹ Servidor AION detenido');
    }

    function connectHotReloadStream() {
      const es = new EventSource('/__aion/events');
      es.onmessage = async (ev) => {
        try {
          const msg = JSON.parse(ev.data);
          if (msg.type === 'hot_reload') {
            await loadViewport(currentViewport, false);
            reportAgentState();
            showToast('⚡ Hot Reload (rev #' + msg.revision + ') — estado #S preservado');
          } else if (msg.type === 'hot_restart') {
            await loadViewport(currentViewport, true);
            reportAgentState();
            showToast('🔄 Hot Restart (rev #' + msg.revision + ') — estado #S reiniciado');
          } else if (msg.type === 'check_error') {
            showErrorOverlay(msg.report);
            showToast('Error de compilación detectado');
          } else if (msg.type === 'agent_command') {
            await handleAgentCommand(msg.command || {});
          }
        } catch (_) {}
      };
    }

    async function reportAgentState() {
      try {
        await fetch('/__aion/agent/state', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({
            viewport: currentViewport,
            active_screens: activeScreens,
            signals,
            url: location.href,
            revision: bundle?.revision || 0
          })
        });
      } catch (_) {}
    }

    async function handleAgentCommand(cmd) {
      if (!cmd || !cmd.type) return;
      if (cmd.type === 'reload') {
        await loadViewport(currentViewport, false);
      } else if (cmd.type === 'restart') {
        await loadViewport(currentViewport, true);
      } else if (cmd.type === 'viewport' && cmd.viewport) {
        await loadViewport(cmd.viewport, false);
      } else if (cmd.type === 'preload') {
        if (cmd.viewport && cmd.viewport !== currentViewport) {
          await loadViewport(cmd.viewport, false);
        }
        if (cmd.seed && typeof cmd.seed === 'object') {
          for (const [k, v] of Object.entries(cmd.seed)) {
            signals[k] = coerceSignalValue(k, v);
            markComputedDirty(k);
            markDirtyPersist(k);
          }
          savePersistedSignals();
        }
        if (cmd.screen) {
          for (const n of (bundle?.program?.nodes || [])) {
            if (n.kind?.node_type === 'ui' && n.kind.widget === 'ROUTER') {
              activeScreens[n.id] = cmd.screen;
            }
          }
        }
        render();
      } else if (cmd.type === 'nav' && cmd.screen) {
        for (const n of (bundle?.program?.nodes || [])) {
          if (n.kind?.node_type === 'ui' && n.kind.widget === 'ROUTER') {
            activeScreens[n.id] = cmd.screen;
          }
        }
        render();
      } else if (cmd.type === 'tap' && (cmd.node || cmd.target)) {
        const id = cmd.node || cmd.target;
        const found = (bundle?.program?.nodes || []).find(n => n.id === id && n.kind?.node_type === 'ui');
        if (found) await runNodeEvent(found.kind, 'tap', null);
      } else if (cmd.type === 'change' && (cmd.node || cmd.target)) {
        const id = cmd.node || cmd.target;
        const found = (bundle?.program?.nodes || []).find(n => n.id === id && n.kind?.node_type === 'ui');
        if (found) {
          const bindArg = (found.kind.args || []).find(a => a.named?.key === 'bind');
          const sigId = bindArg?.named?.val?.node_ref;
          if (sigId) {
            signals[sigId] = coerceSignalValue(sigId, cmd.value);
            markComputedDirty(sigId);
            markDirtyPersist(sigId);
            savePersistedSignals();
          }
          await runNodeEvent(found.kind, 'change', cmd.value);
        }
      }
      await reportAgentState();
    }

    async function bootWithQueryParams() {
      const qs = new URLSearchParams(location.search);
      const vp = qs.get('viewport') || 'mobile';
      await loadViewport(vp, true);
      const seedRaw = qs.get('seed');
      const screen = qs.get('screen');
      if (seedRaw || screen) {
        let seed = null;
        if (seedRaw) {
          try { seed = JSON.parse(seedRaw); } catch (_) {}
        }
        await handleAgentCommand({ type: 'preload', seed, screen });
      } else {
        await reportAgentState();
      }
    }

    window.addEventListener('keydown', (e) => {
      if (document.activeElement?.tagName === 'INPUT') return;
      if (e.key === 'r') triggerHotReload();
      if (e.key === 'R') triggerHotRestart();
    });

    bootWithQueryParams();
    connectHotReloadStream();
  </script>
</body>
</html>
"#;

#[derive(Clone)]
pub struct LiveApp {
    pub revision: u64,
    pub program: Program,
    pub proto: String,
    pub api_router: Router,
    pub last_error: Option<DiagnosticReport>,
}

#[derive(Clone)]
pub struct WebState {
    pub file_path: Option<PathBuf>,
    pub registry: Arc<ExtRegistry>,
    pub config: RuntimeConfig,
    pub live: Arc<RwLock<LiveApp>>,
    pub events_tx: broadcast::Sender<String>,
    pub agent_state: Arc<RwLock<Option<serde_json::Value>>>,
    pub shutdown_notify: Arc<tokio::sync::Notify>,
}

impl WebState {
    pub fn new(
        file_path: Option<PathBuf>,
        program: Program,
        registry: Arc<ExtRegistry>,
        config: RuntimeConfig,
    ) -> Result<Self, String> {
        let api_router = build_router(program.clone(), registry.clone(), config.clone())
            .map_err(|e| e.to_string())?;
        let proto = generate_proto3(&program);
        let (events_tx, _) = broadcast::channel(64);
        Ok(Self {
            file_path,
            registry,
            config,
            live: Arc::new(RwLock::new(LiveApp {
                revision: 1,
                program,
                proto,
                api_router,
                last_error: None,
            })),
            events_tx,
            agent_state: Arc::new(RwLock::new(None)),
            shutdown_notify: Arc::new(tokio::sync::Notify::new()),
        })
    }

    /// Re-reads and validates `file_path` from disk.
    /// When `restart` is `false`, emits `hot_reload` (preserving `#S` signals).
    /// When `restart` is `true`, emits `hot_restart` (resetting `#S` signals).
    pub fn reload_from_disk(&self, restart: bool) -> Result<u64, DiagnosticReport> {
        let Some(ref path) = self.file_path else {
            let rev = self.live.read().unwrap().revision;
            let ev = if restart { "hot_restart" } else { "hot_reload" };
            let _ = self
                .events_tx
                .send(json!({ "type": ev, "revision": rev }).to_string());
            return Ok(rev);
        };

        let prog = match parse_file_with_includes(path) {
            Ok(p) => p,
            Err(diags) => {
                let report = DiagnosticReport::from_diagnostics(diags);
                self.live.write().unwrap().last_error = Some(report.clone());
                let _ = self
                    .events_tx
                    .send(json!({ "type": "check_error", "report": report }).to_string());
                return Err(report);
            }
        };

        let check = check_program(&prog, &self.registry);
        if !check.ok {
            self.live.write().unwrap().last_error = Some(check.clone());
            let _ = self
                .events_tx
                .send(json!({ "type": "check_error", "report": check }).to_string());
            return Err(check);
        }

        let api_router = match build_router(
            prog.clone(),
            self.registry.clone(),
            self.config.clone(),
        ) {
            Ok(r) => r,
            Err(e) => {
                let diag = aion_ast::Diagnostic::error(
                    "E_RUNTIME",
                    aion_ast::Phase::Checker,
                    e.to_string(),
                    aion_ast::Span::default(),
                );
                let report = DiagnosticReport::from_diagnostics(vec![diag]);
                self.live.write().unwrap().last_error = Some(report.clone());
                let _ = self
                    .events_tx
                    .send(json!({ "type": "check_error", "report": report }).to_string());
                return Err(report);
            }
        };

        let proto = generate_proto3(&prog);
        let new_rev = {
            let mut guard = self.live.write().unwrap();
            guard.revision += 1;
            guard.program = prog;
            guard.proto = proto;
            guard.api_router = api_router;
            guard.last_error = None;
            guard.revision
        };

        let ev_type = if restart { "hot_restart" } else { "hot_reload" };
        let _ = self
            .events_tx
            .send(json!({ "type": ev_type, "revision": new_rev }).to_string());
        Ok(new_rev)
    }
}

pub fn build_web_router(state: WebState) -> Router {
    Router::new()
        .route("/", get(serve_index))
        .route("/__aion/bundle.json", get(serve_bundle))
        .route("/__aion/events", get(serve_sse_events))
        .route("/__aion/reload", post(handle_hot_reload))
        .route("/__aion/restart", post(handle_hot_restart))
        .route("/__aion/agent/command", post(handle_agent_command))
        .route(
            "/__aion/agent/state",
            get(get_agent_state).post(post_agent_state),
        )
        .route("/__aion/shutdown", post(handle_shutdown))
        .route("/ext/{*path}", get(serve_ext_asset))
        .fallback(forward_to_live_api)
        .with_state(state)
}

pub async fn serve_web(
    file_path: Option<PathBuf>,
    program: Program,
    registry: Arc<ExtRegistry>,
    config: RuntimeConfig,
    open_browser: bool,
) -> Result<(), String> {
    let port = extract_port(&program).unwrap_or(8080);
    let state = WebState::new(file_path.clone(), program, registry, config)?;
    let shutdown_notify = state.shutdown_notify.clone();

    // Spawn live file watcher for automatic Hot Reload on save.
    if let Some(watch_path) = file_path {
        let watcher_state = state.clone();
        tokio::spawn(async move {
            let mut last_mtime: Option<SystemTime> = fs::metadata(&watch_path)
                .and_then(|m| m.modified())
                .ok();
            let mut ticker = tokio::time::interval(Duration::from_millis(300));
            loop {
                ticker.tick().await;
                let cur_mtime = fs::metadata(&watch_path)
                    .and_then(|m| m.modified())
                    .ok();
                if cur_mtime != last_mtime && cur_mtime.is_some() {
                    last_mtime = cur_mtime;
                    match watcher_state.reload_from_disk(false) {
                        Ok(rev) => eprintln!("⚡ AION Hot Reload -> rev #{rev}"),
                        Err(report) => eprintln!(
                            "AION Hot Reload error ({} issue(s))",
                            report.error_count
                        ),
                    }
                }
            }
        });
    }

    let router = build_web_router(state);
    let addr = format!("127.0.0.1:{port}");
    let url = format!("http://{addr}");
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .map_err(|e| format!("failed to bind {addr}: {e}"))?;

    eprintln!("AION Web Preview (Hot Reload enabled) running at {url}");
    eprintln!("Press Ctrl+C to stop the server.");

    if open_browser {
        open_url_in_browser(&url);
    }

    // Race axum::serve against OS termination signals (SIGINT/SIGTERM/SIGHUP) and UI shutdown button.
    // Dropping the serve future immediately closes open SSE connections and frees the port.
    tokio::select! {
        res = axum::serve(listener, router) => {
            res.map_err(|e| format!("server error: {e}"))
        }
        _ = wait_for_termination_signal() => {
            eprintln!("\nAION Web Preview stopped.");
            Ok(())
        }
        _ = shutdown_notify.notified() => {
            // Brief flush so the HTTP response to /__aion/shutdown reaches the browser.
            tokio::time::sleep(Duration::from_millis(80)).await;
            eprintln!("\nAION Web Preview stopped from browser.");
            Ok(())
        }
    }
}

fn open_url_in_browser(url: &str) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();

    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();

    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
}

async fn wait_for_termination_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut sigterm = signal(SignalKind::terminate()).ok();
        let mut sighup = signal(SignalKind::hangup()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                if let Some(ref mut s) = sigterm {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
            _ = async {
                if let Some(ref mut s) = sighup {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

async fn handle_shutdown(State(state): State<WebState>) -> Response {
    state.shutdown_notify.notify_waiters();
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        r#"{"ok":true,"stopped":true}"#,
    )
        .into_response()
}

fn extract_port(program: &Program) -> Option<u16> {
    for node in &program.nodes {
        if let NodeKind::Srv(srv) = &node.kind {
            for p in &srv.props {
                if p.key == "port" {
                    if let PropValue::Int(port) = p.value {
                        return u16::try_from(port).ok();
                    }
                }
            }
        }
    }
    None
}

async fn serve_index() -> Html<&'static str> {
    static SHELL: OnceLock<String> = OnceLock::new();
    let html = SHELL.get_or_init(|| {
        WEB_SHELL_HTML.replace(
            "/*__AION_CLIENT_EXT_JS__*/",
            crate::web_build::client_ext_runtime_js(),
        )
    });
    Html(html.as_str())
}

async fn serve_ext_asset(
    State(state): State<WebState>,
    AxumPath(rel_path): AxumPath<String>,
) -> Response {
    let parts: Vec<&str> = rel_path.split('/').filter(|s| !s.is_empty()).collect();
    if parts.len() < 4 || parts.iter().any(|p| *p == ".." || p.contains('\\')) {
        return (StatusCode::BAD_REQUEST, "invalid ext asset path").into_response();
    }
    let module_id = format!("{}/{}", parts[0], parts[1]);
    let ver = parts[2];
    let file_rel = parts[3..].join("/");
    let Some(entry) = state.registry.resolve_entry(&module_id, ver) else {
        return (StatusCode::NOT_FOUND, "ext module not found").into_response();
    };
    let Some(root_dir) = entry.backend.plugin_root_dir() else {
        return (StatusCode::NOT_FOUND, "ext module has no local root").into_response();
    };
    let candidate = root_dir.join(&file_rel);
    let Ok(bytes) = fs::read(&candidate) else {
        return (StatusCode::NOT_FOUND, "ext asset not found").into_response();
    };
    let mime = if file_rel.ends_with(".wasm") {
        "application/wasm"
    } else if file_rel.ends_with(".js") || file_rel.ends_with(".mjs") {
        "application/javascript; charset=utf-8"
    } else if file_rel.ends_with(".json") {
        "application/json; charset=utf-8"
    } else {
        "application/octet-stream"
    };
    (StatusCode::OK, [(header::CONTENT_TYPE, mime)], bytes).into_response()
}

async fn handle_hot_reload(State(state): State<WebState>) -> Response {
    match state.reload_from_disk(false) {
        Ok(rev) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json")],
            json!({ "ok": true, "type": "hot_reload", "revision": rev }).to_string(),
        )
            .into_response(),
        Err(report) => (
            StatusCode::BAD_REQUEST,
            [(header::CONTENT_TYPE, "application/json")],
            report.to_json_pretty().unwrap_or_default(),
        )
            .into_response(),
    }
}

async fn handle_hot_restart(State(state): State<WebState>) -> Response {
    match state.reload_from_disk(true) {
        Ok(rev) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json")],
            json!({ "ok": true, "type": "hot_restart", "revision": rev }).to_string(),
        )
            .into_response(),
        Err(report) => (
            StatusCode::BAD_REQUEST,
            [(header::CONTENT_TYPE, "application/json")],
            report.to_json_pretty().unwrap_or_default(),
        )
            .into_response(),
    }
}

async fn handle_agent_command(
    State(state): State<WebState>,
    axum::Json(command): axum::Json<serde_json::Value>,
) -> Response {
    let receivers = state.events_tx.receiver_count();
    let _ = state
        .events_tx
        .send(json!({ "type": "agent_command", "command": command }).to_string());
    (
        StatusCode::OK,
        axum::Json(json!({
            "ok": true,
            "delivered_to": receivers,
            "command": command,
        })),
    )
        .into_response()
}

async fn post_agent_state(
    State(state): State<WebState>,
    axum::Json(snapshot): axum::Json<serde_json::Value>,
) -> Response {
    *state.agent_state.write().unwrap() = Some(snapshot);
    (StatusCode::OK, axum::Json(json!({ "ok": true }))).into_response()
}

async fn get_agent_state(State(state): State<WebState>) -> Response {
    let snap = state.agent_state.read().unwrap().clone();
    match snap {
        Some(val) => (StatusCode::OK, axum::Json(json!({ "ok": true, "state": val }))).into_response(),
        None => (
            StatusCode::OK,
            axum::Json(json!({ "ok": true, "state": null })),
        )
            .into_response(),
    }
}

async fn serve_sse_events(State(state): State<WebState>) -> Response {
    let mut rx = state.events_tx.subscribe();
    let (tx, body_rx) = tokio::sync::mpsc::channel::<Result<String, std::io::Error>>(16);
    tokio::spawn(async move {
        let _ = tx.send(Ok(": connected\n\n".to_string())).await;
        while let Ok(msg) = rx.recv().await {
            if tx.send(Ok(format!("data: {msg}\n\n"))).await.is_err() {
                break;
            }
        }
    });

    let stream = ReceiverStream(body_rx);
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from_stream(stream))
        .unwrap()
}

struct ReceiverStream(tokio::sync::mpsc::Receiver<Result<String, std::io::Error>>);

impl futures_core::Stream for ReceiverStream {
    type Item = Result<String, std::io::Error>;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        self.0.poll_recv(cx)
    }
}

async fn forward_to_live_api(State(state): State<WebState>, req: Request) -> Response {
    let router = state.live.read().unwrap().api_router.clone();
    match router.oneshot(req).await {
        Ok(resp) => resp,
        Err(infallible) => match infallible {},
    }
}

async fn serve_bundle(
    State(state): State<WebState>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let viewport = match query.get("viewport").map(String::as_str) {
        Some("desktop") => Viewport::DESKTOP,
        _ => Viewport::MOBILE,
    };

    let (revision, program, proto, last_error) = {
        let guard = state.live.read().unwrap();
        (
            guard.revision,
            guard.program.clone(),
            guard.proto.clone(),
            guard.last_error.clone(),
        )
    };

    let program = aion_ir::LoweredProgram::for_ui_target(&program)
        .map(|ir| ir.into_program())
        .unwrap_or(program);
    let signal_store = SignalStore::from_program(&program);
    let mut initial_signals = serde_json::Map::new();
    for node in &program.nodes {
        if matches!(node.kind, NodeKind::Signal(_) | NodeKind::Computed(_)) {
            if let Some(val) = signal_store.get(&node.id) {
                initial_signals.insert(
                    node.id.as_str().to_string(),
                    serde_json::to_value(val).unwrap_or(serde_json::Value::Null),
                );
            }
        }
    }

    match compute_layout(&program, viewport, Some(&signal_store)) {
        Ok(layout) => {
            let overflows = layout.detect_overflows();
            let icons = aion_ext::collect_program_icons(&program, &state.registry);
            let ext_plugins =
                crate::web_build::collect_web_ext_plugins_inner(&program, &state.registry, None)
                    .unwrap_or_default();
            let project_meta = crate::web_build::ProjectMeta::load_from_dir(Path::new("."));
            let payload = json!({
                "revision": revision,
                "program": program,
                "signals": initial_signals,
                "icons": icons,
                "extPlugins": ext_plugins,
                "clientEnv": project_meta.client_env,
                "layout": layout,
                "overflows": overflows,
                "proto": proto,
                "last_error": last_error,
            });
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/json")],
                serde_json::to_string(&payload).unwrap(),
            )
                .into_response()
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            [(header::CONTENT_TYPE, "application/json")],
            json!({ "ok": false, "error": err.to_string() }).to_string(),
        )
            .into_response(),
    }
}
