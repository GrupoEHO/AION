// AION Web client runtime implementation for aion/firestore@1.0.0.
// Executes Firestore operations directly from browser / PWA clients via
// Firestore REST API v1, using either an explicit Firebase ID token or
// FIRESTORE_AUTH_TOKEN / FIRESTORE_API_URL / FIRESTORE_DATABASE_ID from clientEnv.

function splitArgsAndEnv(rawArgs) {
  const args = Array.from(rawArgs);
  const clientEnv = args.length > 0 && args[args.length - 1] && typeof args[args.length - 1] === 'object' && !Array.isArray(args[args.length - 1])
    ? args.pop()
    : {};
  return { args, clientEnv };
}

function resolveConfig(clientEnv, explicitToken) {
  const rawBase = (clientEnv.FIRESTORE_API_URL || 'https://firestore.googleapis.com/v1').trim();
  const baseUrl = rawBase.replace(/\/+$/, '');
  const databaseId = (clientEnv.FIRESTORE_DATABASE_ID || '(default)').trim() || '(default)';
  let token = typeof explicitToken === 'string' && explicitToken.trim() ? explicitToken.trim() : '';
  if (!token && typeof clientEnv.FIRESTORE_AUTH_TOKEN === 'string' && clientEnv.FIRESTORE_AUTH_TOKEN.trim()) {
    token = clientEnv.FIRESTORE_AUTH_TOKEN.trim();
  }
  return { baseUrl, databaseId, token };
}

function encodePathSegments(path) {
  return String(path || '')
    .split('/')
    .filter((seg) => seg.length > 0)
    .map((seg) => encodeURIComponent(seg))
    .join('/');
}

function docsRoot(baseUrl, projectId, databaseId) {
  return `${baseUrl}/projects/${encodeURIComponent(projectId)}/databases/${encodeURIComponent(databaseId)}/documents`;
}

function collectionUrl(baseUrl, projectId, databaseId, collection) {
  const root = docsRoot(baseUrl, projectId, databaseId);
  const col = encodePathSegments(collection);
  return col ? `${root}/${col}` : root;
}

function docUrl(baseUrl, projectId, databaseId, collection, docId) {
  return `${collectionUrl(baseUrl, projectId, databaseId, collection)}/${encodeURIComponent(docId)}`;
}

function jsonToFsValue(val) {
  if (val === null || val === undefined) {
    return { nullValue: null };
  }
  if (typeof val === 'boolean') {
    return { booleanValue: val };
  }
  if (typeof val === 'number') {
    if (Number.isInteger(val)) {
      return { integerValue: String(val) };
    }
    return { doubleValue: val };
  }
  if (typeof val === 'string') {
    return { stringValue: val };
  }
  if (Array.isArray(val)) {
    return { arrayValue: { values: val.map(jsonToFsValue) } };
  }
  if (typeof val === 'object') {
    return { mapValue: { fields: mapToFsFields(val, false) } };
  }
  return { stringValue: String(val) };
}

function mapToFsFields(obj, stripId = true) {
  const fields = {};
  if (!obj || typeof obj !== 'object' || Array.isArray(obj)) {
    return fields;
  }
  for (const [k, v] of Object.entries(obj)) {
    if (stripId && k === '_id') continue;
    fields[k] = jsonToFsValue(v);
  }
  return fields;
}

function fsValueToJson(val) {
  if (!val || typeof val !== 'object') return null;
  if ('nullValue' in val) return null;
  if ('booleanValue' in val) return Boolean(val.booleanValue);
  if ('integerValue' in val) {
    const n = Number.parseInt(String(val.integerValue), 10);
    return Number.isNaN(n) ? val.integerValue : n;
  }
  if ('doubleValue' in val) return Number(val.doubleValue);
  if ('stringValue' in val) return String(val.stringValue);
  if ('timestampValue' in val) return String(val.timestampValue);
  if ('referenceValue' in val) return String(val.referenceValue);
  if ('bytesValue' in val) return String(val.bytesValue);
  if ('arrayValue' in val) {
    const arr = val.arrayValue && Array.isArray(val.arrayValue.values) ? val.arrayValue.values : [];
    return arr.map(fsValueToJson);
  }
  if ('mapValue' in val) {
    const out = {};
    const fields = (val.mapValue && val.mapValue.fields) || {};
    for (const [k, v] of Object.entries(fields)) {
      out[k] = fsValueToJson(v);
    }
    return out;
  }
  return null;
}

function fsDocToJson(doc) {
  const out = {};
  if (doc && typeof doc.name === 'string') {
    const parts = doc.name.split('/');
    const id = parts[parts.length - 1];
    if (id) out._id = id;
  }
  const fields = (doc && doc.fields) || {};
  for (const [k, v] of Object.entries(fields)) {
    out[k] = fsValueToJson(v);
  }
  return out;
}

function mapStatusToError(status, bodyText) {
  let code = 'network_error';
  if (status === 404) code = 'not_found';
  else if (status === 401 || status === 403) code = 'unauthorized';
  else if (status === 400) code = 'invalid_argument';

  let detail = bodyText || `HTTP ${status}`;
  try {
    const parsed = JSON.parse(bodyText);
    if (parsed && parsed.error && parsed.error.message) {
      detail = parsed.error.message;
    }
  } catch {
    // keep raw text
  }
  return new Error(`${code}: ${detail}`);
}

async function fsRequest(url, method, token, body) {
  const headers = {};
  if (token) {
    headers.Authorization = token.startsWith('Bearer ') ? token : `Bearer ${token}`;
  }
  if (body !== undefined) {
    headers['Content-Type'] = 'application/json';
  }
  let res;
  try {
    res = await fetch(url, {
      method,
      headers,
      body: body !== undefined ? JSON.stringify(body) : undefined,
    });
  } catch (err) {
    throw new Error(`network_error: ${err?.message || String(err)}`);
  }
  const text = await res.text();
  if (!res.ok) {
    throw mapStatusToError(res.status, text);
  }
  if (!text) return {};
  try {
    return JSON.parse(text);
  } catch {
    return {};
  }
}

export async function get_doc() {
  const { args, clientEnv } = splitArgsAndEnv(arguments);
  const [projectId, collection, docId, token] = args;
  const cfg = resolveConfig(clientEnv, token);
  const url = docUrl(cfg.baseUrl, projectId, cfg.databaseId, collection, docId);
  const doc = await fsRequest(url, 'GET', cfg.token);
  return fsDocToJson(doc);
}

export async function set_doc() {
  const { args, clientEnv } = splitArgsAndEnv(arguments);
  const [projectId, collection, docId, data, token] = args;
  if (!data || typeof data !== 'object' || Array.isArray(data)) {
    throw new Error('invalid_argument: document data must be a map');
  }
  const cfg = resolveConfig(clientEnv, token);
  const url = docUrl(cfg.baseUrl, projectId, cfg.databaseId, collection, docId);
  const doc = await fsRequest(url, 'PATCH', cfg.token, {
    fields: mapToFsFields(data, true),
  });
  return fsDocToJson(doc);
}

export async function add_doc() {
  const { args, clientEnv } = splitArgsAndEnv(arguments);
  const [projectId, collection, data, token] = args;
  if (!data || typeof data !== 'object' || Array.isArray(data)) {
    throw new Error('invalid_argument: document data must be a map');
  }
  const cfg = resolveConfig(clientEnv, token);
  const url = collectionUrl(cfg.baseUrl, projectId, cfg.databaseId, collection);
  const doc = await fsRequest(url, 'POST', cfg.token, {
    fields: mapToFsFields(data, true),
  });
  return fsDocToJson(doc);
}

export async function update_doc() {
  const { args, clientEnv } = splitArgsAndEnv(arguments);
  const [projectId, collection, docId, data, token] = args;
  if (!data || typeof data !== 'object' || Array.isArray(data)) {
    throw new Error('invalid_argument: document data must be a map');
  }
  const keys = Object.keys(data).filter((k) => k !== '_id');
  if (keys.length === 0) {
    throw new Error('invalid_argument: update_doc requires at least one non-_id field');
  }
  const cfg = resolveConfig(clientEnv, token);
  const mask = keys.map((k) => `updateMask.fieldPaths=${encodeURIComponent(k)}`).join('&');
  const url = `${docUrl(cfg.baseUrl, projectId, cfg.databaseId, collection, docId)}?${mask}`;
  const doc = await fsRequest(url, 'PATCH', cfg.token, {
    fields: mapToFsFields(data, true),
  });
  return fsDocToJson(doc);
}

export async function delete_doc() {
  const { args, clientEnv } = splitArgsAndEnv(arguments);
  const [projectId, collection, docId, token] = args;
  const cfg = resolveConfig(clientEnv, token);
  const url = docUrl(cfg.baseUrl, projectId, cfg.databaseId, collection, docId);
  await fsRequest(url, 'DELETE', cfg.token);
  return null;
}

export async function list_docs() {
  const { args, clientEnv } = splitArgsAndEnv(arguments);
  const [projectId, collection, limitArg, tokenArg] = args;
  let limit = 100;
  let token = tokenArg;
  if (typeof limitArg === 'number' && Number.isFinite(limitArg) && limitArg > 0) {
    limit = Math.floor(limitArg);
  } else if (typeof limitArg === 'string' && !tokenArg) {
    // Handles defensive call shapes gracefully
    token = limitArg;
  }
  const cfg = resolveConfig(clientEnv, token);
  const url = `${collectionUrl(cfg.baseUrl, projectId, cfg.databaseId, collection)}?pageSize=${limit}`;
  const body = await fsRequest(url, 'GET', cfg.token);
  const docs = Array.isArray(body.documents) ? body.documents : [];
  return docs.map(fsDocToJson);
}

export async function query_eq() {
  const { args, clientEnv } = splitArgsAndEnv(arguments);
  const [projectId, collection, field, value, limitArg, tokenArg] = args;
  const limit = typeof limitArg === 'number' && Number.isFinite(limitArg) && limitArg > 0
    ? Math.floor(limitArg)
    : 100;
  const cfg = resolveConfig(clientEnv, tokenArg);
  const segments = String(collection || '').split('/').filter((s) => s.length > 0);
  if (segments.length === 0) {
    throw new Error('invalid_argument: collection is required');
  }
  const collectionId = segments[segments.length - 1];
  const parentSegments = segments.slice(0, -1);
  const root = docsRoot(cfg.baseUrl, projectId, cfg.databaseId);
  const parentUrl = parentSegments.length > 0
    ? `${root}/${parentSegments.map((s) => encodeURIComponent(s)).join('/')}`
    : root;
  const url = `${parentUrl}:runQuery`;
  const rows = await fsRequest(url, 'POST', cfg.token, {
    structuredQuery: {
      from: [{ collectionId }],
      where: {
        fieldFilter: {
          field: { fieldPath: String(field) },
          op: 'EQUAL',
          value: jsonToFsValue(value),
        },
      },
      limit,
    },
  });
  if (!Array.isArray(rows)) return [];
  return rows.filter((row) => row && row.document).map((row) => fsDocToJson(row.document));
}
