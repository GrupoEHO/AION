<<<<<<< HEAD
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};

use aion_ast::{DiagnosticReport, NodeKind, Program, PropValue};
use aion_checker::check_program;
use aion_ext::ExtRegistry;
use aion_parser::parse_file_with_includes;
use aion_runtime_net::{build_router, generate_proto3, RuntimeConfig};
use aion_runtime_ui::{compute_layout, SignalStore, Viewport};
use axum::body::Body;
use axum::extract::{Query, Request, State};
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
    .aion-inp { border: 1px solid #CBD5E1; padding: 0 12px; color: #0F172A; font-size: 14px; outline: none; }
    .aion-inp:focus { border-color: #2563EB; box-shadow: 0 0 0 2px rgba(37,99,235,.2); }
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

    function savePersistedSignals() {
      for (const id of persistedSet) {
        try {
          localStorage.setItem(STORAGE_PREFIX + id, JSON.stringify(signals[id]));
        } catch (_) {}
      }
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
        const valField = getUiArg(ui, 'value_field', null);
        const lblField = getUiArg(ui, 'label_field', null);
        return signals[optSig].map(entry => {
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

    function isNodeVisible(id, nodeMap, parentMap) {
      if (isInsideDynamicListTemplate(id, nodeMap, parentMap)) return false;
      let mc = id;
      while (mc) {
        const mu = nodeMap[mc];
        if (mu?.widget === 'MODAL' && !truthy(sigVal(getUiArg(mu, 'open', 0)))) return false;
        const visArg = getUiArg(mu, 'visible', null);
        if (visArg !== undefined) {
          const visVal = (typeof visArg === 'string' && (visArg.startsWith('#S') || visArg.startsWith('#C'))) ? sigVal(visArg) : visArg;
          if (!truthy(visVal)) return false;
        }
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

    function resolveText(tpl, itemCtx) {
      let out = String(tpl ?? '');
      out = out.replace(/\{(#(?:S|C)[A-Za-z0-9_]*)(?:\.([A-Za-z0-9_.]+))?\}/g, (m, sigId, path) => {
        if (!(sigId in signals)) return m;
        let cur = signals[sigId];
        if (path) {
          for (const part of path.split('.')) {
            if (cur && typeof cur === 'object' && part in cur) cur = cur[part];
            else return '';
          }
        }
        return (typeof cur === 'object' && cur !== null) ? JSON.stringify(cur) : String(cur ?? '');
      });
      if (itemCtx && itemCtx.item !== undefined) {
        if (itemCtx.item && typeof itemCtx.item === 'object') {
          for (const [fk, fv] of Object.entries(itemCtx.item)) {
            out = out.replaceAll('{item.' + fk + '}', String(fv ?? ''));
          }
        } else {
          out = out.replaceAll('{item}', String(itemCtx.item ?? ''));
        }
      }
      return out;
    }

    function evalExpr(expr, resObj, itemCtx) {
      if (!expr || !expr.kind) return null;
      const k = expr.kind.expr_kind;
      const v = expr.kind.value;
      if (k === 'int' || k === 'float' || k === 'str' || k === 'bool') return v;
      if (k === 'node_ref') return signals[v];
      if (k === 'ident') {
        if (v === 'res') return resObj;
        if (v === 'item') return itemCtx?.item;
        if (v === 'index') return itemCtx?.index;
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

    function recomputeComputedSignals() {
      if (!bundle?.program?.nodes) return;
      const computed = bundle.program.nodes.filter(n => n.kind?.node_type === 'computed');
      for (let pass = 0; pass < Math.min(computed.length + 1, 8); pass++) {
        let changed = false;
        for (const n of computed) {
          const next = evalExpr(n.kind.expr, null, null);
          if (signals[n.id] !== next) {
            signals[n.id] = next;
            changed = true;
          }
        }
        if (!changed) break;
      }
    }

    function expandActionList(act, depth) {
      if (!act || (depth || 0) > 8) return [];
      if (act.action_kind === 'block') {
        return (act.actions || []).flatMap(a => expandActionList(a, (depth || 0) + 1));
      }
      if (act.action_kind === 'generic' && act.name === 'RUN') {
        const actId = act.args?.[0]?.kind?.value;
        const actNode = (bundle?.program?.nodes || []).find(n => n.id === actId && n.kind?.node_type === 'action');
        if (actNode) {
          return (actNode.kind.actions || []).flatMap(a => expandActionList(a, (depth || 0) + 1));
        }
        return [];
      }
      return [act];
    }

    async function runNodeEvent(ui, evName, itemCtx) {
      const handlers = (ui.events || []).filter(e => e.event === evName);
      if (!handlers.length) return;
      let needsRender = false;

      for (const handler of handlers) {
        if (handler.guard && !truthy(evalExpr(handler.guard, null, itemCtx))) continue;
        for (const act of expandActionList(handler.action, 0)) {
        if (act.action_kind === 'generic') {
          if (act.name === 'NAV') {
            const target = act.args?.[0]?.kind?.value;
            if (target) {
              savePersistedSignals();
              navigateTo(target);
              needsRender = false;
            }
            continue;
          }
          if (act.name === 'BEEP') { aionBeep(); continue; }
          if (act.name === 'CLIPBOARD') { aionClipboard(evalExpr(act.args?.[0], null, itemCtx)); continue; }
          if (act.name === 'NOTIFY') {
            aionNotify(
              resolveText(String(evalExpr(act.args?.[0], null, itemCtx) ?? ''), itemCtx),
              resolveText(String(evalExpr(act.args?.[1], null, itemCtx) ?? ''), itemCtx)
            );
            continue;
          }
          if (act.name === 'SETAT') {
            const sigId = act.args?.[0]?.kind?.value;
            const idx = Number(evalExpr(act.args?.[1], null, itemCtx));
            const val = evalExpr(act.args?.[2], null, itemCtx);
            if (sigId && Array.isArray(signals[sigId]) && idx >= 0 && idx < signals[sigId].length) {
              const cur = [...signals[sigId]];
              cur[idx] = val;
              signals[sigId] = cur;
              recomputeComputedSignals();
              needsRender = true;
            }
            continue;
          }
          if (act.name === 'PUSH') {
            const sigId = act.args?.[0]?.kind?.value;
            const elem = evalExpr(act.args?.[1], null, itemCtx);
            if (sigId) {
              const cur = Array.isArray(signals[sigId]) ? [...signals[sigId]] : [];
              cur.push(elem);
              signals[sigId] = cur;
              recomputeComputedSignals();
              needsRender = true;
            }
            continue;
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
              recomputeComputedSignals();
              needsRender = true;
            }
            continue;
          }
          if (act.name === 'UPDATE_WHERE') {
            const sigId = act.args?.[0]?.kind?.value;
            const field = String(evalExpr(act.args?.[1], null, itemCtx) ?? '');
            const matchVal = evalExpr(act.args?.[2], null, itemCtx);
            const patch = evalExpr(act.args?.[3], null, itemCtx);
            if (sigId && Array.isArray(signals[sigId]) && patch && typeof patch === 'object') {
              signals[sigId] = signals[sigId].map((el) => {
                if (el && typeof el === 'object' && el[field] === matchVal) {
                  return { ...el, ...patch };
                }
                return el;
              });
              recomputeComputedSignals();
              needsRender = true;
            }
            continue;
          }
          if (act.name === 'REMOVE_WHERE') {
            const sigId = act.args?.[0]?.kind?.value;
            const field = String(evalExpr(act.args?.[1], null, itemCtx) ?? '');
            const matchVal = evalExpr(act.args?.[2], null, itemCtx);
            if (sigId && Array.isArray(signals[sigId])) {
              signals[sigId] = signals[sigId].filter((el) => !(el && typeof el === 'object' && el[field] === matchVal));
              recomputeComputedSignals();
              needsRender = true;
            }
            continue;
          }
        }
        if (act.action_kind === 'toast') {
          showToast(resolveText(String(evalExpr(act.message, null, itemCtx) ?? ''), itemCtx));
          continue;
        }
        if (act.action_kind === 'set') {
          signals[act.signal] = coerceSignalValue(act.signal, evalExpr(act.value, null, itemCtx));
          recomputeComputedSignals();
          needsRender = true;
          continue;
        }
        if (act.action_kind === 'call') {
          const apiNode = bundle.program.nodes.find(n => n.id === act.api)?.kind;
          if (!apiNode) continue;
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
            const data = await resp.json();
            document.getElementById('api-view').textContent = JSON.stringify(data, null, 2);
            if (!resp.ok) throw new Error(data.error || ('HTTP ' + resp.status));
            if (act.bind) {
              signals[act.bind.signal] = evalExpr(act.bind.value, data, itemCtx);
              needsRender = true;
            }
            showToast('Respuesta OK de ' + act.api);
          } catch (err) {
            const errHandler = (ui.events || []).find(e => e.event === 'err');
            if (errHandler && errHandler.action.action_kind === 'toast') {
              showToast(evalExpr(errHandler.action.message, null, itemCtx) || String(err));
            } else {
              showToast('Error: ' + err.message);
            }
            break;
          }
        }
        }
      }

      if (needsRender) {
        recomputeComputedSignals();
        savePersistedSignals();
        renderStage();
      }
    }

    async function handleNodeClick(ui) {
      return runNodeEvent(ui, 'tap', null);
    }

    function renderDynamicNode(tplId, nodeMap, itemCtx) {
      const ui = nodeMap[tplId];
      if (!ui || ui.node_type !== 'ui') return null;
      if (ui.widget === 'TXT') {
        const span = document.createElement('span');
        span.style.fontSize = (getUiArg(ui, 'size', 0) ?? 14) + 'px';
        span.style.fontWeight = String(getUiArg(ui, 'weight', 1) ?? 400);
        span.style.color = getUiArg(ui, 'color', 2) ?? '#0F172A';
        if (ui.body?.body_kind === 'text') span.textContent = resolveText(ui.body.value.template, itemCtx);
        return span;
      }
      if (ui.widget === 'BTN') {
        const btn = document.createElement('button');
        btn.className = 'aion-btn';
        btn.style.display = 'inline-flex';
        btn.style.alignItems = 'center';
        btn.style.width = (getUiArg(ui, 'w', 0) ?? 90) + 'px';
        btn.style.height = (getUiArg(ui, 'h', 1) ?? 32) + 'px';
        btn.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 6) + 'px';
        btn.style.background = getUiArg(ui, 'bg', 3) ?? '#2563EB';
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
      div.style.padding = (padY !== undefined ? padY : 8) + 'px ' + (padX !== undefined ? padX : 10) + 'px';
      div.style.background = getUiArg(ui, 'bg', null) ?? '#FFFFFF';
      div.style.borderRadius = (getUiArg(ui, 'r', null) ?? 8) + 'px';
      const bdr = getUiArg(ui, 'border', null);
      if (bdr) applyBorderStyle(div, bdr); else div.style.border = '1px solid #E2E8F0';
      applyShadowStyle(div, getUiArg(ui, 'shadow', null));
      for (const ch of (ui.body?.body_kind === 'children' ? ui.body.value : [])) {
        const c = renderDynamicNode(ch, nodeMap, itemCtx);
        if (c) div.appendChild(c);
      }
      return div;
    }

    function updateSignalsUI() {
      recomputeComputedSignals();
      const displaySignals = {};
      for (const [k, v] of Object.entries(signals)) {
        displaySignals[k] = (sensitiveSet.has(k) && v !== '' && v !== null && v !== undefined) ? '••••••••' : v;
      }
      document.getElementById('signals-view').textContent = JSON.stringify(displaySignals, null, 2);
      for (const el of document.querySelectorAll('[data-template]')) {
        el.textContent = resolveText(el.dataset.template);
      }
    }

    function renderStage() {
      recomputeComputedSignals();
      if (window.__aionTicking && ['INPUT', 'SELECT'].includes(document.activeElement?.tagName)) {
        updateSignalsUI();
        return;
      }
      const stage = document.getElementById('stage');
      const vp = bundle.layout.viewport;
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
          el.onclick = () => handleNodeClick(ui);
        } else if (ui.widget === 'INP') {
          const isMultiline = hasUiFlag(ui, 'multiline');
          el = document.createElement(isMultiline ? 'textarea' : 'input');
          el.className = 'aion-node aion-inp';
          if (!isMultiline) el.type = String(getUiArg(ui, 'type', null) || 'text');
          else { el.style.padding = '8px 12px'; el.style.resize = 'none'; }
          const radius = getUiArg(ui, 'r', 2) ?? 6;
          const bg = resolveColor(getUiArg(ui, 'bg', 3), '#FFFFFF');
          const boundSig = getUiArg(ui, 'bind', 4);
          el.style.borderRadius = radius + 'px';
          el.style.background = bg;
          const inpColor = resolveColor(getUiArg(ui, 'color', null), null);
          if (inpColor) el.style.color = inpColor;
          applyBorderStyle(el, getUiArg(ui, 'border', null));
          applyShadowStyle(el, getUiArg(ui, 'shadow', null));
          const phColor = resolveColor(getUiArg(ui, 'placeholder_color', null), null);
          if (phColor) el.style.setProperty('--aion-ph', phColor);
          if (ui.body?.body_kind === 'text') el.placeholder = ui.body.value.template;
          if (boundSig) {
            el.value = signals[boundSig] ?? '';
            el.addEventListener('input', e => {
              signals[boundSig] = coerceSignalValue(boundSig, e.target.value);
              savePersistedSignals();
              updateSignalsUI();
            });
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
          const offBg = getUiArg(ui, 'off', 2) ?? '#CBD5E1';
          const onBg = getUiArg(ui, 'on', 3) ?? '#2563EB';
          const isOn = boundSig ? truthy(signals[boundSig]) : false;
          el = document.createElement('button');
          el.className = 'aion-node';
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
          const color = getUiArg(ui, 'color', 1) ?? '#0F172A';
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
          if (ui.widget === 'MODAL') el.style.background = 'rgba(15,23,42,.55)';
          if (ui.widget === 'FLEX') {
            const fBg = resolveColor(getUiArg(ui, 'bg', null), null);
            const fR = getUiArg(ui, 'r', null);
            const fBorder = getUiArg(ui, 'border', null);
            if (fBg) el.style.background = fBg;
            if (fR !== undefined) el.style.borderRadius = fR + 'px';
            if (fBorder) applyBorderStyle(el, fBorder);
            applyShadowStyle(el, getUiArg(ui, 'shadow', null));
            if (isScrollFlex) {
              el.style.overflow = 'auto';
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
              el.style.display = 'flex';
              const lDir = getUiArg(ui, 'dir', 0);
              el.style.flexDirection = (lDir === 'h' || lDir === 'row') ? 'row' : 'column';
              el.style.alignItems = 'stretch';
              el.style.gap = (getUiArg(ui, 'gap', 1) ?? 8) + 'px';
              const items = Array.isArray(signals[listSig]) ? signals[listSig] : [];
              const tplId = ui.body?.body_kind === 'children' ? ui.body.value[0] : null;
              if (tplId) {
                items.forEach((item, index) => {
                  const rowEl = renderDynamicNode(tplId, nodeMap, { item, index });
                  if (rowEl) el.appendChild(rowEl);
                });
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
            showToast('⚡ Hot Reload (rev #' + msg.revision + ') — estado #S preservado');
          } else if (msg.type === 'hot_restart') {
            await loadViewport(currentViewport, true);
            showToast('🔄 Hot Restart (rev #' + msg.revision + ') — estado #S reiniciado');
          } else if (msg.type === 'check_error') {
            showErrorOverlay(msg.report);
            showToast('Error de compilación detectado');
          }
        } catch (_) {}
      };
    }

    window.addEventListener('keydown', (e) => {
      if (document.activeElement?.tagName === 'INPUT') return;
      if (e.key === 'r') triggerHotReload();
      if (e.key === 'R') triggerHotRestart();
    });

    loadViewport('mobile', true);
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
        .route("/__aion/shutdown", post(handle_shutdown))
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
    Html(WEB_SHELL_HTML)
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

    let program = aion_ast::expand_components(&program).unwrap_or(program);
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
            let payload = json!({
                "revision": revision,
                "program": program,
                "signals": initial_signals,
                "icons": icons,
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
=======
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};

use aion_ast::{DiagnosticReport, NodeKind, Program, PropValue};
use aion_checker::check_program;
use aion_ext::ExtRegistry;
use aion_parser::parse_file_with_includes;
use aion_runtime_net::{build_router, generate_proto3, RuntimeConfig};
use aion_runtime_ui::{compute_layout, SignalStore, Viewport};
use axum::body::Body;
use axum::extract::{Query, Request, State};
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
    .aion-inp { border: 1px solid #CBD5E1; padding: 0 12px; color: #0F172A; font-size: 14px; outline: none; }
    .aion-inp:focus { border-color: #2563EB; box-shadow: 0 0 0 2px rgba(37,99,235,.2); }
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

    function savePersistedSignals() {
      for (const id of persistedSet) {
        try {
          localStorage.setItem(STORAGE_PREFIX + id, JSON.stringify(signals[id]));
        } catch (_) {}
      }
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

    function isNodeVisible(id, nodeMap, parentMap) {
      if (isInsideDynamicListTemplate(id, nodeMap, parentMap)) return false;
      let mc = id;
      while (mc) {
        const mu = nodeMap[mc];
        if (mu?.widget === 'MODAL' && !truthy(sigVal(getUiArg(mu, 'open', 0)))) return false;
        const visArg = getUiArg(mu, 'visible', null);
        if (visArg !== undefined) {
          const visVal = (typeof visArg === 'string' && (visArg.startsWith('#S') || visArg.startsWith('#C'))) ? sigVal(visArg) : visArg;
          if (!truthy(visVal)) return false;
        }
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

    function resolveText(tpl, itemCtx) {
      let out = String(tpl ?? '');
      out = out.replace(/\{(#(?:S|C)[A-Za-z0-9_]*)(?:\.([A-Za-z0-9_.]+))?\}/g, (m, sigId, path) => {
        if (!(sigId in signals)) return m;
        let cur = signals[sigId];
        if (path) {
          for (const part of path.split('.')) {
            if (cur && typeof cur === 'object' && part in cur) cur = cur[part];
            else return '';
          }
        }
        return (typeof cur === 'object' && cur !== null) ? JSON.stringify(cur) : String(cur ?? '');
      });
      if (itemCtx && itemCtx.item !== undefined) {
        if (itemCtx.item && typeof itemCtx.item === 'object') {
          for (const [fk, fv] of Object.entries(itemCtx.item)) {
            out = out.replaceAll('{item.' + fk + '}', String(fv ?? ''));
          }
        } else {
          out = out.replaceAll('{item}', String(itemCtx.item ?? ''));
        }
      }
      return out;
    }

    function evalExpr(expr, resObj, itemCtx) {
      if (!expr || !expr.kind) return null;
      const k = expr.kind.expr_kind;
      const v = expr.kind.value;
      if (k === 'int' || k === 'float' || k === 'str' || k === 'bool') return v;
      if (k === 'node_ref') return signals[v];
      if (k === 'ident') {
        if (v === 'res') return resObj;
        if (v === 'item') return itemCtx?.item;
        if (v === 'index') return itemCtx?.index;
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

    function recomputeComputedSignals() {
      if (!bundle?.program?.nodes) return;
      const computed = bundle.program.nodes.filter(n => n.kind?.node_type === 'computed');
      for (let pass = 0; pass < Math.min(computed.length + 1, 8); pass++) {
        let changed = false;
        for (const n of computed) {
          const next = evalExpr(n.kind.expr, null, null);
          if (signals[n.id] !== next) {
            signals[n.id] = next;
            changed = true;
          }
        }
        if (!changed) break;
      }
    }

    function expandActionList(act, depth) {
      if (!act || (depth || 0) > 8) return [];
      if (act.action_kind === 'block') {
        return (act.actions || []).flatMap(a => expandActionList(a, (depth || 0) + 1));
      }
      if (act.action_kind === 'generic' && act.name === 'RUN') {
        const actId = act.args?.[0]?.kind?.value;
        const actNode = (bundle?.program?.nodes || []).find(n => n.id === actId && n.kind?.node_type === 'action');
        if (actNode) {
          return (actNode.kind.actions || []).flatMap(a => expandActionList(a, (depth || 0) + 1));
        }
        return [];
      }
      return [act];
    }

    async function runNodeEvent(ui, evName, itemCtx) {
      const handlers = (ui.events || []).filter(e => e.event === evName);
      if (!handlers.length) return;
      let needsRender = false;

      for (const handler of handlers) {
        if (handler.guard && !truthy(evalExpr(handler.guard, null, itemCtx))) continue;
        for (const act of expandActionList(handler.action, 0)) {
        if (act.action_kind === 'generic') {
          if (act.name === 'NAV') {
            const target = act.args?.[0]?.kind?.value;
            if (target) {
              savePersistedSignals();
              navigateTo(target);
              needsRender = false;
            }
            continue;
          }
          if (act.name === 'BEEP') { aionBeep(); continue; }
          if (act.name === 'CLIPBOARD') { aionClipboard(evalExpr(act.args?.[0], null, itemCtx)); continue; }
          if (act.name === 'NOTIFY') {
            aionNotify(
              resolveText(String(evalExpr(act.args?.[0], null, itemCtx) ?? ''), itemCtx),
              resolveText(String(evalExpr(act.args?.[1], null, itemCtx) ?? ''), itemCtx)
            );
            continue;
          }
          if (act.name === 'SETAT') {
            const sigId = act.args?.[0]?.kind?.value;
            const idx = Number(evalExpr(act.args?.[1], null, itemCtx));
            const val = evalExpr(act.args?.[2], null, itemCtx);
            if (sigId && Array.isArray(signals[sigId]) && idx >= 0 && idx < signals[sigId].length) {
              const cur = [...signals[sigId]];
              cur[idx] = val;
              signals[sigId] = cur;
              recomputeComputedSignals();
              needsRender = true;
            }
            continue;
          }
          if (act.name === 'PUSH') {
            const sigId = act.args?.[0]?.kind?.value;
            const elem = evalExpr(act.args?.[1], null, itemCtx);
            if (sigId) {
              const cur = Array.isArray(signals[sigId]) ? [...signals[sigId]] : [];
              cur.push(elem);
              signals[sigId] = cur;
              recomputeComputedSignals();
              needsRender = true;
            }
            continue;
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
              recomputeComputedSignals();
              needsRender = true;
            }
            continue;
          }
          if (act.name === 'UPDATE_WHERE') {
            const sigId = act.args?.[0]?.kind?.value;
            const field = String(evalExpr(act.args?.[1], null, itemCtx) ?? '');
            const matchVal = evalExpr(act.args?.[2], null, itemCtx);
            const patch = evalExpr(act.args?.[3], null, itemCtx);
            if (sigId && Array.isArray(signals[sigId]) && patch && typeof patch === 'object') {
              signals[sigId] = signals[sigId].map((el) => {
                if (el && typeof el === 'object' && el[field] === matchVal) {
                  return { ...el, ...patch };
                }
                return el;
              });
              recomputeComputedSignals();
              needsRender = true;
            }
            continue;
          }
          if (act.name === 'REMOVE_WHERE') {
            const sigId = act.args?.[0]?.kind?.value;
            const field = String(evalExpr(act.args?.[1], null, itemCtx) ?? '');
            const matchVal = evalExpr(act.args?.[2], null, itemCtx);
            if (sigId && Array.isArray(signals[sigId])) {
              signals[sigId] = signals[sigId].filter((el) => !(el && typeof el === 'object' && el[field] === matchVal));
              recomputeComputedSignals();
              needsRender = true;
            }
            continue;
          }
        }
        if (act.action_kind === 'toast') {
          showToast(resolveText(String(evalExpr(act.message, null, itemCtx) ?? ''), itemCtx));
          continue;
        }
        if (act.action_kind === 'set') {
          signals[act.signal] = coerceSignalValue(act.signal, evalExpr(act.value, null, itemCtx));
          recomputeComputedSignals();
          needsRender = true;
          continue;
        }
        if (act.action_kind === 'call') {
          const apiNode = bundle.program.nodes.find(n => n.id === act.api)?.kind;
          if (!apiNode) continue;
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
            const data = await resp.json();
            document.getElementById('api-view').textContent = JSON.stringify(data, null, 2);
            if (!resp.ok) throw new Error(data.error || ('HTTP ' + resp.status));
            if (act.bind) {
              signals[act.bind.signal] = evalExpr(act.bind.value, data, itemCtx);
              needsRender = true;
            }
            showToast('Respuesta OK de ' + act.api);
          } catch (err) {
            const errHandler = (ui.events || []).find(e => e.event === 'err');
            if (errHandler && errHandler.action.action_kind === 'toast') {
              showToast(evalExpr(errHandler.action.message, null, itemCtx) || String(err));
            } else {
              showToast('Error: ' + err.message);
            }
            break;
          }
        }
        }
      }

      if (needsRender) {
        recomputeComputedSignals();
        savePersistedSignals();
        renderStage();
      }
    }

    async function handleNodeClick(ui) {
      return runNodeEvent(ui, 'tap', null);
    }

    function renderDynamicNode(tplId, nodeMap, itemCtx) {
      const ui = nodeMap[tplId];
      if (!ui || ui.node_type !== 'ui') return null;
      if (ui.widget === 'TXT') {
        const span = document.createElement('span');
        span.style.fontSize = (getUiArg(ui, 'size', 0) ?? 14) + 'px';
        span.style.fontWeight = String(getUiArg(ui, 'weight', 1) ?? 400);
        span.style.color = getUiArg(ui, 'color', 2) ?? '#0F172A';
        if (ui.body?.body_kind === 'text') span.textContent = resolveText(ui.body.value.template, itemCtx);
        return span;
      }
      if (ui.widget === 'BTN') {
        const btn = document.createElement('button');
        btn.className = 'aion-btn';
        btn.style.display = 'inline-flex';
        btn.style.alignItems = 'center';
        btn.style.width = (getUiArg(ui, 'w', 0) ?? 90) + 'px';
        btn.style.height = (getUiArg(ui, 'h', 1) ?? 32) + 'px';
        btn.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 6) + 'px';
        btn.style.background = getUiArg(ui, 'bg', 3) ?? '#2563EB';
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
      div.style.padding = (padY !== undefined ? padY : 8) + 'px ' + (padX !== undefined ? padX : 10) + 'px';
      div.style.background = getUiArg(ui, 'bg', null) ?? '#FFFFFF';
      div.style.borderRadius = (getUiArg(ui, 'r', null) ?? 8) + 'px';
      const bdr = getUiArg(ui, 'border', null);
      if (bdr) applyBorderStyle(div, bdr); else div.style.border = '1px solid #E2E8F0';
      applyShadowStyle(div, getUiArg(ui, 'shadow', null));
      for (const ch of (ui.body?.body_kind === 'children' ? ui.body.value : [])) {
        const c = renderDynamicNode(ch, nodeMap, itemCtx);
        if (c) div.appendChild(c);
      }
      return div;
    }

    function updateSignalsUI() {
      recomputeComputedSignals();
      const displaySignals = {};
      for (const [k, v] of Object.entries(signals)) {
        displaySignals[k] = (sensitiveSet.has(k) && v !== '' && v !== null && v !== undefined) ? '••••••••' : v;
      }
      document.getElementById('signals-view').textContent = JSON.stringify(displaySignals, null, 2);
      for (const el of document.querySelectorAll('[data-template]')) {
        el.textContent = resolveText(el.dataset.template);
      }
    }

    function renderStage() {
      recomputeComputedSignals();
      if (window.__aionTicking && ['INPUT', 'SELECT'].includes(document.activeElement?.tagName)) {
        updateSignalsUI();
        return;
      }
      const stage = document.getElementById('stage');
      const vp = bundle.layout.viewport;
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
          el.onclick = () => handleNodeClick(ui);
        } else if (ui.widget === 'INP') {
          const isMultiline = hasUiFlag(ui, 'multiline');
          el = document.createElement(isMultiline ? 'textarea' : 'input');
          el.className = 'aion-node aion-inp';
          if (!isMultiline) el.type = String(getUiArg(ui, 'type', null) || 'text');
          else { el.style.padding = '8px 12px'; el.style.resize = 'none'; }
          const radius = getUiArg(ui, 'r', 2) ?? 6;
          const bg = resolveColor(getUiArg(ui, 'bg', 3), '#FFFFFF');
          const boundSig = getUiArg(ui, 'bind', 4);
          el.style.borderRadius = radius + 'px';
          el.style.background = bg;
          const inpColor = resolveColor(getUiArg(ui, 'color', null), null);
          if (inpColor) el.style.color = inpColor;
          applyBorderStyle(el, getUiArg(ui, 'border', null));
          applyShadowStyle(el, getUiArg(ui, 'shadow', null));
          const phColor = resolveColor(getUiArg(ui, 'placeholder_color', null), null);
          if (phColor) el.style.setProperty('--aion-ph', phColor);
          if (ui.body?.body_kind === 'text') el.placeholder = ui.body.value.template;
          if (boundSig) {
            el.value = signals[boundSig] ?? '';
            el.addEventListener('input', e => {
              signals[boundSig] = coerceSignalValue(boundSig, e.target.value);
              savePersistedSignals();
              updateSignalsUI();
            });
          }
        } else if (ui.widget === 'SEL' || ui.widget === 'SELECT') {
          el = document.createElement('select');
          el.className = 'aion-node aion-sel';
          const radius = getUiArg(ui, 'r', 2) ?? 6;
          const bg = resolveColor(getUiArg(ui, 'bg', 3), '#FFFFFF');
          const boundSig = getUiArg(ui, 'bind', 4);
          el.style.borderRadius = radius + 'px';
          el.style.background = bg;
          const selColor = resolveColor(getUiArg(ui, 'color', null), null);
          if (selColor) el.style.color = selColor;
          applyBorderStyle(el, getUiArg(ui, 'border', null));
          applyShadowStyle(el, getUiArg(ui, 'shadow', null));
          const opts = extractSelectOptions(ui);
          const curVal = boundSig ? String(signals[boundSig] ?? '') : '';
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
              savePersistedSignals();
            }
            await runNodeEvent(ui, 'change', null);
            await runNodeEvent(ui, 'tap', null);
            renderStage();
          });
        } else if (ui.widget === 'SW' || ui.widget === 'SWITCH') {
          const boundSig = getUiArg(ui, 'bind', 4);
          const offBg = getUiArg(ui, 'off', 2) ?? '#CBD5E1';
          const onBg = getUiArg(ui, 'on', 3) ?? '#2563EB';
          const isOn = boundSig ? truthy(signals[boundSig]) : false;
          el = document.createElement('button');
          el.className = 'aion-node';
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
          const color = getUiArg(ui, 'color', 1) ?? '#0F172A';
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
          if (ui.widget === 'MODAL') el.style.background = 'rgba(15,23,42,.55)';
          if (ui.widget === 'FLEX') {
            const fBg = resolveColor(getUiArg(ui, 'bg', null), null);
            const fR = getUiArg(ui, 'r', null);
            const fBorder = getUiArg(ui, 'border', null);
            if (fBg) el.style.background = fBg;
            if (fR !== undefined) el.style.borderRadius = fR + 'px';
            if (fBorder) applyBorderStyle(el, fBorder);
            applyShadowStyle(el, getUiArg(ui, 'shadow', null));
            if (isScrollFlex) {
              el.style.overflow = 'auto';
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
              el.style.display = 'flex';
              const lDir = getUiArg(ui, 'dir', 0);
              el.style.flexDirection = (lDir === 'h' || lDir === 'row') ? 'row' : 'column';
              el.style.alignItems = 'stretch';
              el.style.gap = (getUiArg(ui, 'gap', 1) ?? 8) + 'px';
              const items = Array.isArray(signals[listSig]) ? signals[listSig] : [];
              const tplId = ui.body?.body_kind === 'children' ? ui.body.value[0] : null;
              if (tplId) {
                items.forEach((item, index) => {
                  const rowEl = renderDynamicNode(tplId, nodeMap, { item, index });
                  if (rowEl) el.appendChild(rowEl);
                });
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
            showToast('⚡ Hot Reload (rev #' + msg.revision + ') — estado #S preservado');
          } else if (msg.type === 'hot_restart') {
            await loadViewport(currentViewport, true);
            showToast('🔄 Hot Restart (rev #' + msg.revision + ') — estado #S reiniciado');
          } else if (msg.type === 'check_error') {
            showErrorOverlay(msg.report);
            showToast('Error de compilación detectado');
          }
        } catch (_) {}
      };
    }

    window.addEventListener('keydown', (e) => {
      if (document.activeElement?.tagName === 'INPUT') return;
      if (e.key === 'r') triggerHotReload();
      if (e.key === 'R') triggerHotRestart();
    });

    loadViewport('mobile', true);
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
        .route("/__aion/shutdown", post(handle_shutdown))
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
    Html(WEB_SHELL_HTML)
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

    let program = aion_ast::expand_components(&program).unwrap_or(program);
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
            let payload = json!({
                "revision": revision,
                "program": program,
                "signals": initial_signals,
                "icons": icons,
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
>>>>>>> 5f1bc0f21ce799cb0f8afc52593a55ca128324b2
