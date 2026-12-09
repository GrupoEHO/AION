const DEFAULT_IDENTITY_TOOLKIT_BASE = 'https://identitytoolkit.googleapis.com/v1';
const DEFAULT_SECURETOKEN_BASE = 'https://securetoken.googleapis.com/v1';

function resolveBase(clientEnv, key, fallback) {
  const raw = clientEnv && typeof clientEnv[key] === 'string' ? clientEnv[key].trim() : '';
  return raw ? raw.replace(/\/+$/, '') : fallback;
}

function resolveApiKey(apiKey, clientEnv) {
  const k = String(apiKey ?? '').trim();
  if (k) return k;
  const envKey = clientEnv && typeof clientEnv.FIREBASE_API_KEY === 'string' ? clientEnv.FIREBASE_API_KEY.trim() : '';
  if (!envKey) throw new Error('unauthorized');
  return envKey;
}

function mapFirebaseRestError(bodyObj) {
  const rawMsg = String(bodyObj?.error?.message || '');
  const code = rawMsg.split(':')[0].trim();
  switch (code) {
    case 'EMAIL_NOT_FOUND':
    case 'USER_NOT_FOUND':
      return 'user_not_found';
    case 'INVALID_PASSWORD':
    case 'INVALID_LOGIN_CREDENTIALS':
    case 'USER_DISABLED':
      return 'invalid_credentials';
    case 'EMAIL_EXISTS':
      return 'email_exists';
    case 'WEAK_PASSWORD':
      return 'weak_password';
    case 'INVALID_EMAIL':
      return 'invalid_email';
    case 'TOKEN_EXPIRED':
      return 'expired_token';
    case 'INVALID_ID_TOKEN':
    case 'INVALID_REFRESH_TOKEN':
    case 'INVALID_GRANT_TYPE':
      return 'invalid_token';
    default:
      return 'network_error';
  }
}

async function firebasePostJson(url, payload) {
  let resp;
  try {
    resp = await fetch(url, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(payload),
    });
  } catch (_) {
    throw new Error('network_error');
  }
  const data = await resp.json().catch(() => ({}));
  if (!resp.ok) {
    throw new Error(mapFirebaseRestError(data));
  }
  return data;
}

function parseExpiresIn(v) {
  const n = Number(v);
  return Number.isFinite(n) && n > 0 ? Math.trunc(n) : 3600;
}

function reqStr(val, errCode) {
  const s = String(val ?? '').trim();
  if (!s) throw new Error(errCode);
  return s;
}

export async function sign_in_email(email, password, apiKey, clientEnv) {
  const em = reqStr(email, 'invalid_email');
  const pw = reqStr(password, 'invalid_credentials');
  const key = resolveApiKey(apiKey, clientEnv);
  const base = resolveBase(clientEnv, 'FIREBASE_IDENTITY_TOOLKIT_URL', DEFAULT_IDENTITY_TOOLKIT_BASE);
  const res = await firebasePostJson(`${base}/accounts:signInWithPassword?key=${encodeURIComponent(key)}`, {
    email: em,
    password: pw,
    returnSecureToken: true,
  });
  return {
    uid: String(res.localId || ''),
    email: String(res.email || em),
    id_token: String(res.idToken || ''),
    refresh_token: String(res.refreshToken || ''),
    expires_in: parseExpiresIn(res.expiresIn),
  };
}

export async function sign_up_email(email, password, apiKey, clientEnv) {
  const em = reqStr(email, 'invalid_email');
  const pw = reqStr(password, 'weak_password');
  const key = resolveApiKey(apiKey, clientEnv);
  const base = resolveBase(clientEnv, 'FIREBASE_IDENTITY_TOOLKIT_URL', DEFAULT_IDENTITY_TOOLKIT_BASE);
  const res = await firebasePostJson(`${base}/accounts:signUp?key=${encodeURIComponent(key)}`, {
    email: em,
    password: pw,
    returnSecureToken: true,
  });
  return {
    uid: String(res.localId || ''),
    email: String(res.email || em),
    id_token: String(res.idToken || ''),
    refresh_token: String(res.refreshToken || ''),
    expires_in: parseExpiresIn(res.expiresIn),
  };
}

export async function refresh_token(refreshTok, apiKey, clientEnv) {
  const tok = reqStr(refreshTok, 'invalid_token');
  const key = resolveApiKey(apiKey, clientEnv);
  const base = resolveBase(clientEnv, 'FIREBASE_SECURETOKEN_URL', DEFAULT_SECURETOKEN_BASE);
  const res = await firebasePostJson(`${base}/token?key=${encodeURIComponent(key)}`, {
    grant_type: 'refresh_token',
    refresh_token: tok,
  });
  return {
    uid: String(res.user_id || ''),
    email: '',
    id_token: String(res.id_token || ''),
    refresh_token: String(res.refresh_token || tok),
    expires_in: parseExpiresIn(res.expires_in),
  };
}

export async function send_password_reset(email, apiKey, clientEnv) {
  const em = reqStr(email, 'invalid_email');
  const key = resolveApiKey(apiKey, clientEnv);
  const base = resolveBase(clientEnv, 'FIREBASE_IDENTITY_TOOLKIT_URL', DEFAULT_IDENTITY_TOOLKIT_BASE);
  await firebasePostJson(`${base}/accounts:sendOobCode?key=${encodeURIComponent(key)}`, {
    requestType: 'PASSWORD_RESET',
    email: em,
  });
  return null;
}

export async function get_user(idToken, apiKey, clientEnv) {
  const tok = reqStr(idToken, 'invalid_token');
  const key = resolveApiKey(apiKey, clientEnv);
  const base = resolveBase(clientEnv, 'FIREBASE_IDENTITY_TOOLKIT_URL', DEFAULT_IDENTITY_TOOLKIT_BASE);
  const res = await firebasePostJson(`${base}/accounts:lookup?key=${encodeURIComponent(key)}`, {
    idToken: tok,
  });
  const user = Array.isArray(res.users) ? res.users[0] : null;
  if (!user) throw new Error('user_not_found');
  return {
    uid: String(user.localId || ''),
    email: String(user.email || ''),
    display_name: String(user.displayName || ''),
    photo_url: String(user.photoUrl || ''),
    verified: Boolean(user.emailVerified),
  };
}

export async function update_profile(idToken, displayName, photoUrl, apiKey, clientEnv) {
  const tok = reqStr(idToken, 'invalid_token');
  const dn = String(displayName ?? '');
  const pu = String(photoUrl ?? '');
  const key = resolveApiKey(apiKey, clientEnv);
  const base = resolveBase(clientEnv, 'FIREBASE_IDENTITY_TOOLKIT_URL', DEFAULT_IDENTITY_TOOLKIT_BASE);
  const res = await firebasePostJson(`${base}/accounts:update?key=${encodeURIComponent(key)}`, {
    idToken: tok,
    displayName: dn,
    photoUrl: pu,
    returnSecureToken: false,
  });
  return {
    uid: String(res.localId || ''),
    email: String(res.email || ''),
    display_name: String(res.displayName ?? dn),
    photo_url: String(res.photoUrl ?? pu),
    verified: Boolean(res.emailVerified),
  };
}

export async function delete_account(idToken, apiKey, clientEnv) {
  const tok = reqStr(idToken, 'invalid_token');
  const key = resolveApiKey(apiKey, clientEnv);
  const base = resolveBase(clientEnv, 'FIREBASE_IDENTITY_TOOLKIT_URL', DEFAULT_IDENTITY_TOOLKIT_BASE);
  await firebasePostJson(`${base}/accounts:delete?key=${encodeURIComponent(key)}`, {
    idToken: tok,
  });
  return null;
}
