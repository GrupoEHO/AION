// AION Web Runtime — WASM Transport Adapter (`aion-web-wasm`)
import init, { AionWasmApp } from './pkg/aion_web_wasm.js?v=__AION_CACHE_TAG__';

const AION_RUNTIME_MODE = 'wasm';
const APP_VERSION = "__AION_FULL_VERSION__";
const AION_BUNDLE_URL = './aion_bundle.json?v=__AION_CACHE_TAG__';
let wasmApp = null;
let signals = {};
const batchDirtySignals = new Map();

function currentSignals() {
  return signals;
}

function isNodeInActiveRoute(id, parents, nodeMap) {
  let cur = id;
  while (cur) {
    const p = parents[cur];
    if (!p) break;
    const pUi = nodeMap[p];
    if (pUi?.widget === 'ROUTER' && activeScreens[p] && activeScreens[p] !== cur) return false;
    cur = p;
  }
  return true;
}

function collectActiveComputedIds() {
  if (!bundle?.program?.nodes) return [];
  const nodeMap = {};
  const parents = {};
  for (const n of bundle.program.nodes) {
    nodeMap[n.id] = n.kind;
    if (n.kind?.node_type === 'ui') {
      if (n.kind.body?.body_kind === 'children') {
        for (const c of n.kind.body.value) parents[c] = n.id;
      }
      for (const a of (n.kind.args || [])) {
        if (a?.arg_kind === 'named' && (a.value?.key === 'swipe_start' || a.value?.key === 'swipe_end') && a.value?.value?.arg_kind === 'node_ref') {
          parents[a.value.value.value] = n.id;
        }
      }
    }
  }
  const active = new Set();
  const visitedActions = new Set();
  const scanStr = (s) => {
    if (typeof s !== 'string') return;
    const re = /#(C[A-Za-z0-9_]*)/g;
    let m;
    while ((m = re.exec(s)) !== null) {
      if (!m[0].startsWith('#CFG') && !m[0].startsWith('#CMP')) active.add(m[0]);
    }
  };
  const scanActionById = (actId) => {
    if (typeof actId !== 'string' || !actId.startsWith('#ACT') || visitedActions.has(actId)) return;
    visitedActions.add(actId);
    const actNode = actionMap[actId] || bundle.program.nodes.find(x => x.id === actId && x.kind?.node_type === 'action');
    if (actNode?.kind) scanExpr(actNode.kind);
  };
  const scanExpr = (e) => {
    if (typeof e === 'string') {
      if (e.includes('#C')) scanStr(e);
      if (e.startsWith('#ACT')) scanActionById(e);
      return;
    }
    if (!e || typeof e !== 'object') return;
    if (e.expr_kind === 'node_ref' && typeof e.value === 'string') {
      if (e.value.startsWith('#C') && !e.value.startsWith('#CFG') && !e.value.startsWith('#CMP')) {
        active.add(e.value);
      } else if (e.value.startsWith('#ACT')) {
        scanActionById(e.value);
      }
    }
    if (e.action_kind === 'call' && typeof e.api === 'string') {
      const apiNode = apiMap[e.api] || nodeMap[e.api];
      if (apiNode) {
        scanExpr(apiNode.props);
        const srvNode = srvMap[apiNode.srv_ref] || nodeMap[apiNode.srv_ref];
        if (srvNode) scanExpr(srvNode.props);
      }
    }
    if (Array.isArray(e)) {
      for (let i = 0; i < e.length; i++) scanExpr(e[i]);
      return;
    }
    for (const v of Object.values(e)) {
      if (typeof v === 'string') {
        if (v.includes('#C')) scanStr(v);
        if (v.startsWith('#ACT')) scanActionById(v);
      } else if (v && typeof v === 'object') {
        scanExpr(v);
      }
    }
  };
  for (const n of bundle.program.nodes) {
    if (n.kind?.node_type !== 'ui') continue;
    if (!isNodeInActiveRoute(n.id, parents, nodeMap)) continue;
    if (n.kind.body?.body_kind === 'text') scanStr(n.kind.body.value.template);
    if (n.kind.body?.body_kind === 'options') (n.kind.body.value || []).forEach(scanStr);
    for (const a of (n.kind.args || [])) {
      const v = a?.arg_kind === 'named' ? a.value?.value : a;
      if (!v) continue;
      if (v.arg_kind === 'node_ref' && typeof v.value === 'string' && v.value.startsWith('#C') && !v.value.startsWith('#CFG') && !v.value.startsWith('#CMP')) {
        active.add(v.value);
      } else if (v.arg_kind === 'str') {
        scanStr(v.value);
      } else if (v.arg_kind === 'expr') {
        scanExpr(v.value?.kind || v.value);
      }
    }
    if (Array.isArray(n.kind.events) && n.kind.events.length > 0) {
      scanExpr(n.kind.events);
    }
  }
  return Array.from(active);
}

function aionSyncActiveComputed() {
  if (!wasmApp || typeof wasmApp.set_active_computed !== 'function') return;
  const hasRouter = (bundle?.program?.nodes || []).some(n => n.kind?.node_type === 'ui' && n.kind.widget === 'ROUTER');
  if (!hasRouter) return;
  try {
    const ids = collectActiveComputedIds();
    const raw = wasmApp.set_active_computed(JSON.stringify(ids));
    const res = JSON.parse(raw);
    if (res && res.delta) Object.assign(signals, res.delta);
  } catch (_) {}
}

function syncSingleSignalToWasm(sigId, val) {
  if (!wasmApp) return;
  if (typeof wasmApp.set_signal_computed_delta === 'function') {
    const raw = wasmApp.set_signal_computed_delta(sigId, JSON.stringify(val));
    try {
      const parsed = JSON.parse(raw);
      if (parsed && parsed.delta) Object.assign(signals, parsed.delta);
    } catch (_) {}
  } else {
    wasmApp.set_signal(sigId, JSON.stringify(val));
    signals = JSON.parse(wasmApp.signals_json());
  }
}

function flushSignalBatchToWasm() {
  if (!wasmApp || batchDirtySignals.size === 0) {
    batchDirtySignals.clear();
    batchOwnedArrays.clear();
    return;
  }
  if (batchDirtySignals.size === 1) {
    const [[sigId, val]] = batchDirtySignals.entries();
    batchDirtySignals.clear();
    batchOwnedArrays.clear();
    syncSingleSignalToWasm(sigId, val);
    return;
  }
  const payload = Object.create(null);
  for (const [k, v] of batchDirtySignals.entries()) payload[k] = v;
  batchDirtySignals.clear();
  batchOwnedArrays.clear();
  if (typeof wasmApp.set_signals_batch_computed_delta === 'function') {
    const raw = wasmApp.set_signals_batch_computed_delta(JSON.stringify(payload));
    try {
      const parsed = JSON.parse(raw);
      if (parsed && parsed.delta) Object.assign(signals, parsed.delta);
    } catch (_) {}
    return;
  }
  for (const [k, v] of Object.entries(payload)) syncSingleSignalToWasm(k, v);
}

function beginSignalBatch() {
  signalBatchDepth++;
}

function endSignalBatch() {
  if (signalBatchDepth > 0) signalBatchDepth--;
  if (signalBatchDepth === 0) flushSignalBatchToWasm();
}

function aionEnsureComputedFreshOverride(sigId) {
  if (!wasmApp || batchDirtySignals.size === 0) return;
  if (!sigId || sigId.startsWith('#C')) flushSignalBatchToWasm();
}

function aionRecomputeComputedOverride() {
  if (!wasmApp || batchDirtySignals.size === 0) return;
  flushSignalBatchToWasm();
}

function aionMarkComputedDirtyOverride() {}

function setSignalSafe(sigId, val) {
  signals[sigId] = val;
  if (signalBatchDepth > 0) {
    batchDirtySignals.set(sigId, val);
  } else {
    syncSingleSignalToWasm(sigId, val);
  }
  markDirtyPersist(sigId);
  if (typeof markSignalDirtyForReconcile === 'function') markSignalDirtyForReconcile(sigId);
}

function aionEncodeProtoIn(apiId, remaining, inputFields, nodeMap) {
  if (wasmApp && typeof wasmApp.encode_proto_in === 'function') {
    return wasmApp.encode_proto_in(apiId, JSON.stringify(remaining));
  }
  return encodeProtoMessage(remaining, inputFields, nodeMap);
}

function aionDecodeProtoOut(apiId, bytes, outputRef, nodeMap) {
  if (wasmApp && typeof wasmApp.decode_proto_out === 'function') {
    return JSON.parse(wasmApp.decode_proto_out(apiId, bytes));
  }
  return decodeProtoMessage(bytes, outputRef, nodeMap);
}

function aionResolveLayout(vw, vh, isDesktop) {
  if (wasmApp && typeof wasmApp.compute_layout_json === 'function') {
    return JSON.parse(wasmApp.compute_layout_json(vw, vh));
  }
  return isDesktop ? bundle.layouts.desktop : bundle.layouts.mobile;
}

function aionBeforeInitProgramCaches() {
  if (wasmApp && typeof wasmApp.signals_json === 'function') {
    signals = JSON.parse(wasmApp.signals_json());
  }
}

function aionWasmMergeChunk(chunk) {
  if (!wasmApp || typeof wasmApp.merge_chunk !== 'function') return;
  try {
    const raw = wasmApp.merge_chunk(JSON.stringify(chunk));
    const parsed = JSON.parse(raw);
    if (parsed && parsed.delta) Object.assign(signals, parsed.delta);
  } catch (_) {}
}

function aionWasmUnloadModule(modName) {
  if (!wasmApp || typeof wasmApp.unload_module !== 'function') return;
  try {
    wasmApp.unload_module(String(modName));
  } catch (_) {}
}

function aionWasmUnloadAllModules() {
  if (!wasmApp || typeof wasmApp.unload_all_modules !== 'function') return;
  try {
    wasmApp.unload_all_modules();
  } catch (_) {}
}

function aionOnApiResult() {}
function aionAfterSignalsUI() {}

async function checkForNewVersion() {
  try {
    const vr = await fetch('./version.json?t=' + Date.now(), { cache: 'no-store' });
    if (!vr.ok) return;
    const info = await vr.json();
    if (info?.fullVersion && info.fullVersion !== APP_VERSION) {
      const key = 'aion_reloaded:' + info.fullVersion;
      if (!sessionStorage.getItem(key)) {
        sessionStorage.setItem(key, '1');
        location.reload();
      }
    }
  } catch (_) {}
}

async function aionBootWasm() {
  checkForNewVersion();
  await init();
  const resp = await fetch(AION_BUNDLE_URL);
  bundle = await resp.json();
  wasmApp = new AionWasmApp(JSON.stringify(bundle.program));
  signals = JSON.parse(wasmApp.signals_json());
  initProgramCaches();
  initPersisted();
  // Sync restored persisted signals into WASM
  for (const sigId of persistedSet) {
    if (sigId in signals) syncSingleSignalToWasm(sigId, signals[sigId]);
  }
  aionSyncActiveComputed();
  if (typeof aionApplyBundleConfig === 'function') aionApplyBundleConfig(bundle);
  renderStage();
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
  startTicks();
  startKeyShortcuts();
  const dispatchNetEvent = (ev) => {
    for (const n of bundle.program.nodes) {
      if (n.kind?.node_type === 'ui' && (n.kind.events || []).some(e => e.event === ev)) {
        runNodeEvent(n.kind, ev, null);
      }
    }
  };
  window.addEventListener('online', () => dispatchNetEvent('online'));
  window.addEventListener('offline', () => dispatchNetEvent('offline'));
  window.addEventListener('resize', handleViewportResize);
  document.addEventListener('focusout', handleFocusOutAfterResize);
}

aionBootWasm();
