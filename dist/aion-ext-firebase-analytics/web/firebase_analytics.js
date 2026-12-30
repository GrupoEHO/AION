const DEFAULT_GA4_MP_ENDPOINT = 'https://www.google-analytics.com/mp/collect';
const DEFAULT_GA4_MP_DEBUG_ENDPOINT = 'https://www.google-analytics.com/debug/mp/collect';
const CLIENT_ID_STORAGE_KEY = 'aion_ga4_client_id';

const state = {
  initialized: false,
  collectionEnabled: true,
  measurementId: '',
  apiSecret: '',
  endpoint: '',
  debugMode: false,
  userId: '',
  userProperties: {},
  clientId: '',
};

function sanitizeName(raw, maxLen) {
  const s = String(raw ?? '').trim();
  if (!s) return '';
  return s.replace(/[^a-zA-Z0-9_]/g, '_').slice(0, maxLen);
}

function getOrCreateClientId() {
  if (state.clientId) return state.clientId;
  try {
    if (typeof localStorage !== 'undefined') {
      const existing = localStorage.getItem(CLIENT_ID_STORAGE_KEY);
      if (existing) {
        state.clientId = existing;
        return existing;
      }
    }
  } catch (_) {}
  const randA = Math.floor(Math.random() * 1e10);
  const randB = Math.floor(Date.now() / 1000);
  const cid = `${randA}.${randB}`;
  state.clientId = cid;
  try {
    if (typeof localStorage !== 'undefined') {
      localStorage.setItem(CLIENT_ID_STORAGE_KEY, cid);
    }
  } catch (_) {}
  return cid;
}

function resolveEnvValue(clientEnv, keys) {
  if (!clientEnv || typeof clientEnv !== 'object') return '';
  for (const key of keys) {
    const val = clientEnv[key];
    if (typeof val === 'string' && val.trim()) return val.trim();
  }
  return '';
}

function applyConfig(config, clientEnv) {
  const cfg = config && typeof config === 'object' ? config : {};
  const mid =
    (typeof cfg.measurement_id === 'string' && cfg.measurement_id.trim()) ||
    resolveEnvValue(clientEnv, [
      'FIREBASE_MEASUREMENT_ID',
      'GA4_MEASUREMENT_ID',
      'FIREBASE_ANALYTICS_MEASUREMENT_ID',
    ]);
  if (mid) state.measurementId = mid;

  const secret =
    (typeof cfg.api_secret === 'string' && cfg.api_secret.trim()) ||
    resolveEnvValue(clientEnv, [
      'FIREBASE_API_SECRET',
      'GA4_API_SECRET',
      'FIREBASE_ANALYTICS_API_SECRET',
    ]);
  if (secret) state.apiSecret = secret;

  const ep =
    (typeof cfg.endpoint === 'string' && cfg.endpoint.trim()) ||
    resolveEnvValue(clientEnv, [
      'FIREBASE_ANALYTICS_ENDPOINT',
      'GA4_MP_ENDPOINT',
    ]);
  if (ep) state.endpoint = ep.replace(/\/+$/, '');

  if (cfg.debug_mode !== undefined) {
    state.debugMode = Boolean(cfg.debug_mode);
  } else {
    const envDebug = resolveEnvValue(clientEnv, [
      'FIREBASE_ANALYTICS_DEBUG_MODE',
      'GA4_DEBUG_MODE',
    ]);
    if (envDebug) state.debugMode = envDebug === 'true' || envDebug === '1';
  }

  if (cfg.collection_enabled !== undefined) {
    state.collectionEnabled = Boolean(cfg.collection_enabled);
  }
  if (typeof cfg.user_id === 'string' && cfg.user_id.trim()) {
    state.userId = cfg.user_id.trim();
  }
  if (typeof cfg.client_id === 'string' && cfg.client_id.trim()) {
    state.clientId = cfg.client_id.trim();
  }
  state.initialized = true;
}

function sanitizeParams(params) {
  const out = {};
  if (!params || typeof params !== 'object' || Array.isArray(params)) return out;
  for (const [k, v] of Object.entries(params)) {
    const key = sanitizeName(k, 40);
    if (!key || v === undefined || v === null) continue;
    if (typeof v === 'number' && Number.isFinite(v)) {
      out[key] = v;
    } else if (typeof v === 'boolean') {
      out[key] = v ? 'true' : 'false';
    } else if (typeof v === 'object') {
      out[key] = JSON.stringify(v).slice(0, 100);
    } else {
      out[key] = String(v).slice(0, 100);
    }
  }
  return out;
}

function getFirebaseJsAnalytics() {
  const custom = globalThis.__AION_FIREBASE_ANALYTICS__;
  if (custom && typeof custom.logEvent === 'function') return custom;
  if (globalThis.firebase && typeof globalThis.firebase.analytics === 'function') {
    try {
      return globalThis.firebase.analytics();
    } catch (_) {
      return null;
    }
  }
  return null;
}

function formatUserPropertiesMp() {
  const out = {};
  for (const [k, v] of Object.entries(state.userProperties)) {
    if (v !== undefined && v !== null) {
      out[k] = { value: String(v).slice(0, 36) };
    }
  }
  return out;
}

async function sendMeasurementProtocol(eventName, eventParams) {
  if (!state.measurementId || !state.apiSecret) return false;
  if (typeof fetch !== 'function') return false;
  const base = state.endpoint
    ? state.endpoint
    : state.debugMode
      ? DEFAULT_GA4_MP_DEBUG_ENDPOINT
      : DEFAULT_GA4_MP_ENDPOINT;
  const url =
    `${base}?measurement_id=${encodeURIComponent(state.measurementId)}` +
    `&api_secret=${encodeURIComponent(state.apiSecret)}`;
  const payload = {
    client_id: getOrCreateClientId(),
    events: [
      {
        name: eventName,
        params: state.debugMode ? { ...eventParams, debug_mode: 1 } : eventParams,
      },
    ],
  };
  if (state.userId) payload.user_id = state.userId;
  const userProps = formatUserPropertiesMp();
  if (Object.keys(userProps).length > 0) {
    payload.user_properties = userProps;
  }
  try {
    const resp = await fetch(url, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(payload),
    });
    return resp.ok;
  } catch (_) {
    return false;
  }
}

export async function init(config, clientEnv) {
  applyConfig(config, clientEnv);
  const fb = getFirebaseJsAnalytics();
  if (fb && typeof fb.setAnalyticsCollectionEnabled === 'function') {
    try {
      fb.setAnalyticsCollectionEnabled(state.collectionEnabled);
    } catch (_) {}
  }
  if (state.userId && fb && typeof fb.setUserId === 'function') {
    try {
      fb.setUserId(state.userId);
    } catch (_) {}
  }
  return true;
}

export async function log_event(name, params, clientEnv) {
  if (!state.initialized) applyConfig({}, clientEnv);
  const eventName = sanitizeName(name, 40);
  if (!eventName) throw new Error('invalid_argument');
  if (!state.collectionEnabled) return true;

  const cleanParams = sanitizeParams(params);
  const fb = getFirebaseJsAnalytics();
  if (fb && typeof fb.logEvent === 'function') {
    try {
      fb.logEvent(eventName, cleanParams);
      return true;
    } catch (_) {}
  }
  if (typeof globalThis.gtag === 'function' && state.measurementId && !state.apiSecret) {
    try {
      globalThis.gtag('event', eventName, cleanParams);
      return true;
    } catch (_) {}
  }
  if (state.measurementId && state.apiSecret) {
    return await sendMeasurementProtocol(eventName, cleanParams);
  }
  // Safe no-op when no Firebase JS SDK or GA4 Measurement Protocol config is provided.
  return true;
}

export async function log_screen_view(screen_name, screen_class, clientEnv) {
  const sn = String(screen_name ?? '').trim();
  if (!sn) throw new Error('invalid_argument');
  const sc = String(screen_class ?? '').trim() || sn;
  return await log_event(
    'screen_view',
    {
      screen_name: sn.slice(0, 100),
      screen_class: sc.slice(0, 100),
    },
    clientEnv,
  );
}

export async function set_user_id(uid, clientEnv) {
  if (!state.initialized) applyConfig({}, clientEnv);
  const val = String(uid ?? '').trim();
  state.userId = val;
  const fb = getFirebaseJsAnalytics();
  if (fb && typeof fb.setUserId === 'function') {
    try {
      fb.setUserId(val || null);
    } catch (_) {}
  }
  if (typeof globalThis.gtag === 'function' && state.measurementId) {
    try {
      globalThis.gtag('config', state.measurementId, { user_id: val || undefined });
    } catch (_) {}
  }
  return true;
}

export async function set_user_property(name, value, clientEnv) {
  if (!state.initialized) applyConfig({}, clientEnv);
  const propName = sanitizeName(name, 24);
  if (!propName) throw new Error('invalid_argument');
  const propVal = String(value ?? '').slice(0, 36);
  if (propVal) {
    state.userProperties[propName] = propVal;
  } else {
    delete state.userProperties[propName];
  }
  const fb = getFirebaseJsAnalytics();
  if (fb && typeof fb.setUserProperties === 'function') {
    try {
      fb.setUserProperties({ [propName]: propVal || null });
    } catch (_) {}
  }
  if (typeof globalThis.gtag === 'function') {
    try {
      globalThis.gtag('set', 'user_properties', { [propName]: propVal || null });
    } catch (_) {}
  }
  return true;
}

export async function set_collection_enabled(enabled, clientEnv) {
  if (!state.initialized) applyConfig({}, clientEnv);
  state.collectionEnabled = Boolean(enabled);
  const fb = getFirebaseJsAnalytics();
  if (fb && typeof fb.setAnalyticsCollectionEnabled === 'function') {
    try {
      fb.setAnalyticsCollectionEnabled(state.collectionEnabled);
    } catch (_) {}
  }
  return true;
}
