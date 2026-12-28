// AION Web Runtime — Pure JS Transport Adapter (Standalone / Desktop)
const AION_RUNTIME_MODE = 'prod';
const APP_VERSION = "__AION_FULL_VERSION__";
const AION_BUNDLE_URL = './aion_bundle.json?v=__AION_CACHE_TAG__';
let signals = {};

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
  return isDesktop ? bundle.layouts.desktop : bundle.layouts.mobile;
}

function aionSyncActiveComputed() {}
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

async function aionBootProd() {
  checkForNewVersion();
  const resp = await fetch(AION_BUNDLE_URL);
  bundle = await resp.json();
  signals = { ...bundle.signals };
  initProgramCaches();
  initPersisted();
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

aionBootProd();
