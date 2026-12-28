// AION Web Runtime — Dev Server Adapter (SSE Hot Reload + Inspector)
const AION_RUNTIME_MODE = 'dev';
let signals = {};
let didInitRoot = false;
let currentViewport = 'mobile';

function currentSignals() {
  return signals;
}

function beginSignalBatch() {
  signalBatchDepth++;
}

function endSignalBatch() {
  if (signalBatchDepth > 0) signalBatchDepth--;
  if (signalBatchDepth === 0) batchOwnedArrays.clear();
}

function setSignalSafe(sigId, val) {
  signals[sigId] = val;
  markComputedDirty(sigId);
  markDirtyPersist(sigId);
  if (typeof markSignalDirtyForReconcile === 'function') markSignalDirtyForReconcile(sigId);
}

function aionEncodeProtoIn(apiId, remaining, inputFields, nodeMap) {
  return encodeProtoMessage(remaining, inputFields, nodeMap);
}

function aionDecodeProtoOut(apiId, bytes, outputRef, nodeMap) {
  return decodeProtoMessage(bytes, outputRef, nodeMap);
}

function aionResolveLayout(vw, vh, isDesktop) {
  if (currentViewport === 'mobile' && bundle?.layouts?.mobile) return bundle.layouts.mobile;
  if (currentViewport === 'desktop' && bundle?.layouts?.desktop) return bundle.layouts.desktop;
  if (bundle?.layout) return bundle.layout;
  return isDesktop ? bundle.layouts.desktop : bundle.layouts.mobile;
}

function aionSyncActiveComputed() {}

function summarizeForInspector(val) {
  if (Array.isArray(val) && val.length > 50) {
    return { __truncated_list: val.length, preview: val.slice(0, 5) };
  }
  return val;
}

function aionAfterSignalsUI() {
  const sigView = document.getElementById('signals-view');
  if (!sigView) return;
  const display = {};
  for (const [k, v] of Object.entries(signals)) {
    display[k] = sensitiveSet.has(k) ? '[REDACTED @sensitive]' : summarizeForInspector(v);
  }
  sigView.textContent = JSON.stringify(display, null, 2);
}

function aionOnApiResult(apiId, data) {
  const apiView = document.getElementById('api-view');
  if (apiView) apiView.textContent = JSON.stringify({ api: apiId, data }, null, 2);
}

function showErrorOverlay(report) {
  const ov = document.getElementById('error-overlay');
  if (!ov) return;
  if (!report) { ov.style.display = 'none'; ov.textContent = ''; return; }
  ov.style.display = 'block';
  ov.textContent = 'Hot Reload Error:\n\n' + JSON.stringify(report, null, 2);
}

async function loadViewport(vp, resetSignals) {
  currentViewport = vp;
  const btnM = document.getElementById('btn-mobile');
  const btnD = document.getElementById('btn-desktop');
  if (btnM) btnM.classList.toggle('active', vp === 'mobile');
  if (btnD) btnD.classList.toggle('active', vp === 'desktop');
  const resp = await fetch('/__aion/bundle.json?viewport=' + vp);
  bundle = await resp.json();
  if (!bundle.layouts) {
    bundle.layouts = { mobile: bundle.layout, desktop: bundle.layout };
  }
  const isInitialLoad = Object.keys(signals).length === 0;
  if (resetSignals || isInitialLoad) {
    signals = { ...bundle.signals };
    initProgramCaches();
    if (resetSignals && !isInitialLoad) {
      for (const n of bundle.program.nodes) {
        if (n.kind?.node_type === 'signal') {
          try { localStorage.removeItem(STORAGE_PREFIX + n.id); } catch (_) {}
        }
      }
    }
    initPersisted();
  } else {
    for (const [k, v] of Object.entries(bundle.signals)) {
      if (!(k in signals)) signals[k] = v;
    }
    initProgramCaches();
    initPersisted();
  }
  const protoView = document.getElementById('proto-view');
  if (protoView) protoView.textContent = bundle.proto || '';
  const badge = document.getElementById('status-badge');
  if (badge) {
    const ovCount = (bundle.overflows || []).length;
    badge.textContent = 'rev #' + bundle.revision + ' · ' + (ovCount === 0 ? 'Layout OK' : (ovCount + ' overflow(s)'));
  }
  showErrorOverlay(bundle.last_error);
  if (typeof aionApplyBundleConfig === 'function') aionApplyBundleConfig(bundle);
  startTicks();
  startKeyShortcuts();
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

async function triggerHotReload() {
  await fetch('/__aion/reload', { method: 'POST' });
}

async function triggerHotRestart() {
  await fetch('/__aion/restart', { method: 'POST' });
}

async function triggerShutdown() {
  try { await fetch('/__aion/shutdown', { method: 'POST' }); } catch (_) {}
  const badge = document.getElementById('status-badge');
  if (badge) badge.textContent = 'Servidor detenido';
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
        setSignalSafe(k, coerceVal(k, v));
      }
      savePersisted();
    }
    if (cmd.screen) {
      for (const n of (bundle?.program?.nodes || [])) {
        if (n.kind?.node_type === 'ui' && n.kind.widget === 'ROUTER') {
          activeScreens[n.id] = cmd.screen;
        }
      }
    }
    renderStage();
  } else if (cmd.type === 'nav' && cmd.screen) {
    for (const n of (bundle?.program?.nodes || [])) {
      if (n.kind?.node_type === 'ui' && n.kind.widget === 'ROUTER') {
        activeScreens[n.id] = cmd.screen;
      }
    }
    renderStage();
  } else if (cmd.type === 'tap' && (cmd.node || cmd.target)) {
    const id = cmd.node || cmd.target;
    const found = (bundle?.program?.nodes || []).find(n => n.id === id && n.kind?.node_type === 'ui');
    if (found) await runNodeEvent(found.kind, 'tap', null);
  } else if (cmd.type === 'change' && (cmd.node || cmd.target)) {
    const id = cmd.node || cmd.target;
    const found = (bundle?.program?.nodes || []).find(n => n.id === id && n.kind?.node_type === 'ui');
    if (found) {
      const bindArg = getUiArg(found.kind, 'bind', null);
      const sigId = typeof bindArg === 'string' && bindArg.startsWith('#S') ? bindArg : null;
      if (sigId) {
        setSignalSafe(sigId, coerceVal(sigId, cmd.value));
        savePersisted();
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
