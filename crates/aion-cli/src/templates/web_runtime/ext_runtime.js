    function resolveExtModuleId(alias) {
      const extNode = (bundle?.program?.nodes || []).find(n => n.kind?.node_type === 'ext' && n.kind?.alias === alias);
      return extNode ? extNode.kind.module_id : null;
    }

    function extractExtMemberCall(expr) {
      if (!expr?.kind || expr.kind.expr_kind !== 'call') return null;
      const callee = expr.kind.value?.callee;
      if (!callee?.kind || callee.kind.expr_kind !== 'member') return null;
      const obj = callee.kind.value?.object;
      if (!obj?.kind || obj.kind.expr_kind !== 'ident') return null;
      const alias = obj.kind.value;
      const moduleId = resolveExtModuleId(alias);
      if (!moduleId) return null;
      return { alias, moduleId, method: callee.kind.value.field, args: expr.kind.value.args || [] };
    }

    async function invokeDesktopExt(alias, method, evArgs) {
      const moduleId = resolveExtModuleId(alias);
      if (!moduleId) return null;
      const ipc = window.__AION_DESKTOP_IPC__;
      if (!ipc || !ipc.url) {
        throw new Error('Desktop #EXT `' + moduleId + '` requires native desktop runtime');
      }
      const resp = await fetch(ipc.url, {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          'X-Aion-Desktop-Token': ipc.token || ''
        },
        body: JSON.stringify({ module: moduleId, alias, method, args: evArgs })
      });
      const body = await resp.json();
      if (!resp.ok || !body.ok) {
        throw new Error(body.error || ('Desktop IPC error ' + resp.status));
      }
      return body.result;
    }

    let __aionWasmExtWorker = null;
    let __aionWasmExtReqId = 1;
    const __aionWasmExtPending = new Map();
    const __aionWebExtModuleCache = new Map();

    function getWasmExtWorker() {
      if (__aionWasmExtWorker) return __aionWasmExtWorker;
      const workerSrc = [
        "const cache = {};",
        "function packPtrLen(ptr, len) { return (BigInt(ptr >>> 0) << 32n) | BigInt(len >>> 0); }",
        "function unpackPtrLen(p) { const b = BigInt.asUintN(64, p); return [Number((b >> 32n) & 0xFFFFFFFFn), Number(b & 0xFFFFFFFFn)]; }",
        "function writeGuestBytes(inst, bytes) { const ptr = inst.exports.aion_alloc(bytes.length); new Uint8Array(inst.exports.memory.buffer, ptr, bytes.length).set(bytes); return ptr; }",
        "function readGuestStr(inst, ptr, len) { return new TextDecoder().decode(new Uint8Array(inst.exports.memory.buffer, ptr, len)); }",
        "async function loadInst(wasmUrl, clientEnv) {",
        "  if (cache[wasmUrl]) return cache[wasmUrl];",
        "  const resp = await fetch(wasmUrl);",
        "  if (!resp.ok) throw new Error('Failed to load WASM plugin: ' + wasmUrl);",
        "  const bytes = await resp.arrayBuffer();",
        "  let inst = null;",
        "  const imports = { aion_host: {",
        "    env_get(kPtr, kLen) { const key = readGuestStr(inst, kPtr, kLen); if (!clientEnv || !(key in clientEnv)) return 0n; const enc = new TextEncoder().encode(String(clientEnv[key])); return packPtrLen(writeGuestBytes(inst, enc), enc.length); },",
        "    env_set() { return 0; },",
        "    fs_read() { return 0n; },",
        "    fs_write() { return -1; },",
        "    clock_now_ms() { return BigInt(Date.now()); },",
        "    http_request(reqPtr, reqLen) {",
        "      try {",
        "        const req = JSON.parse(readGuestStr(inst, reqPtr, reqLen));",
        "        const xhr = new XMLHttpRequest();",
        "        xhr.open(String(req.method || 'GET').toUpperCase(), String(req.url || ''), false);",
        "        if (req.headers && typeof req.headers === 'object') { for (const [hk, hv] of Object.entries(req.headers)) { try { xhr.setRequestHeader(hk, String(hv)); } catch (_) {} } }",
        "        if (Array.isArray(req.body_bytes)) { xhr.send(new Uint8Array(req.body_bytes)); } else { xhr.send(req.body !== undefined && req.body !== null ? String(req.body) : null); }",
        "        const hdrs = {};",
        "        for (const line of (xhr.getAllResponseHeaders() || '').split(/\\r?\\n/)) { const idx = line.indexOf(':'); if (idx > 0) hdrs[line.slice(0, idx).trim().toLowerCase()] = line.slice(idx + 1).trim(); }",
        "        const enc = new TextEncoder().encode(JSON.stringify({ status: xhr.status, body: xhr.responseText || '', headers: hdrs }));",
        "        return packPtrLen(writeGuestBytes(inst, enc), enc.length);",
        "      } catch (err) {",
        "        const enc = new TextEncoder().encode(JSON.stringify({ error: 'network_error: ' + (err?.message || String(err)) }));",
        "        return packPtrLen(writeGuestBytes(inst, enc), enc.length);",
        "      }",
        "    }",
        "  } };",
        "  const compiled = await WebAssembly.instantiate(bytes, imports);",
        "  inst = compiled.instance;",
        "  cache[wasmUrl] = inst;",
        "  return inst;",
        "}",
        "self.onmessage = async (ev) => {",
        "  const { id, wasmUrl, fnName, args, clientEnv } = ev.data;",
        "  try {",
        "    const inst = await loadInst(wasmUrl, clientEnv);",
        "    if (typeof inst.exports.aion_reset === 'function') inst.exports.aion_reset();",
        "    const reqBytes = new TextEncoder().encode(JSON.stringify({ fn: fnName, args }));",
        "    const packed = inst.exports.aion_invoke(writeGuestBytes(inst, reqBytes), reqBytes.length);",
        "    const [resPtr, resLen] = unpackPtrLen(packed);",
        "    const raw = resLen > 0 ? readGuestStr(inst, resPtr, resLen) : '';",
        "    const parsed = raw ? JSON.parse(raw) : { ok: null };",
        "    if (parsed.err !== undefined) self.postMessage({ id, err: String(parsed.err) });",
        "    else self.postMessage({ id, ok: parsed.ok ?? null });",
        "  } catch (e) { self.postMessage({ id, err: e?.message || String(e) }); }",
        "};"
      ].join('\n');
      const url = URL.createObjectURL(new Blob([workerSrc], { type: 'application/javascript' }));
      __aionWasmExtWorker = new Worker(url);
      __aionWasmExtWorker.onmessage = (ev) => {
        const entry = __aionWasmExtPending.get(ev.data.id);
        if (!entry) return;
        __aionWasmExtPending.delete(ev.data.id);
        if (ev.data.err !== undefined) entry.reject(new Error(ev.data.err));
        else entry.resolve(ev.data.ok);
      };
      return __aionWasmExtWorker;
    }

    async function invokeWasmClientExt(wasmUrl, method, evArgs) {
      const absUrl = new URL(wasmUrl, location.href).href;
      const worker = getWasmExtWorker();
      const id = __aionWasmExtReqId++;
      return new Promise((resolve, reject) => {
        __aionWasmExtPending.set(id, { resolve, reject });
        worker.postMessage({
          id,
          wasmUrl: absUrl,
          fnName: method,
          args: evArgs,
          clientEnv: bundle?.clientEnv || {}
        });
      });
    }

    const __aionWsConns = new Map();
    let __aionWsSeq = 1;

    function invokeBuiltInWsExt(method, evArgs) {
      if (method === 'connect') {
        const url = String(evArgs[0] ?? '').trim();
        if (!/^wss?:\/\//i.test(url)) {
          return Promise.reject(new Error('invalid_url: WebSocket URL must start with ws:// or wss://'));
        }
        if (typeof WebSocket === 'undefined') {
          return Promise.reject(new Error('connect_failed: WebSocket API unavailable in this runtime'));
        }
        return new Promise((resolve, reject) => {
          let settled = false;
          const id = 'ws_' + (__aionWsSeq++);
          const queue = [];
          try {
            const ws = new WebSocket(url);
            ws.addEventListener('open', () => {
              __aionWsConns.set(id, { ws, queue });
              if (!settled) { settled = true; resolve(id); }
            });
            ws.addEventListener('message', (ev) => {
              queue.push(typeof ev.data === 'string' ? ev.data : String(ev.data ?? ''));
            });
            ws.addEventListener('close', () => {
              const entry = __aionWsConns.get(id);
              if (entry) entry.closed = true;
            });
            ws.addEventListener('error', () => {
              if (!settled) { settled = true; reject(new Error('connect_failed: WebSocket connection failed')); }
            });
          } catch (e) {
            if (!settled) { settled = true; reject(new Error('connect_failed: ' + String(e))); }
          }
        });
      }
      const connId = String(evArgs[0] ?? '');
      const entry = __aionWsConns.get(connId);
      if (method === 'send') {
        if (!entry || !entry.ws || entry.ws.readyState !== 1) {
          throw new Error('not_connected: WebSocket `' + connId + '` is not open');
        }
        entry.ws.send(String(evArgs[1] ?? ''));
        return true;
      }
      if (method === 'poll') {
        if (!entry) return [];
        return entry.queue.splice(0, entry.queue.length);
      }
      if (method === 'is_open') {
        return Boolean(entry && entry.ws && entry.ws.readyState === 1);
      }
      if (method === 'close') {
        if (entry && entry.ws) {
          try { entry.ws.close(); } catch (_) {}
          __aionWsConns.delete(connId);
        }
        return null;
      }
      throw new Error('Unknown aion/ws method: ' + method);
    }

    function _toUint8Array(data) {
      if (data instanceof Uint8Array) return data;
      if (Array.isArray(data)) return new Uint8Array(data);
      if (typeof data === 'string') {
        try {
          const bin = atob(data);
          const out = new Uint8Array(bin.length);
          for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
          return out;
        } catch (_) {
          return new TextEncoder().encode(data);
        }
      }
      return new Uint8Array(0);
    }

    async function invokeBuiltInPdfAction(alias, method, evArgs) {
      const rawBytes = evArgs[0];
      const filename = String(evArgs[1] ?? 'documento.pdf').trim() || 'documento.pdf';
      const safeName = filename.toLowerCase().endsWith('.pdf') ? filename : (filename + '.pdf');
      if (window.__AION_DESKTOP_IPC__?.url) {
        const arr = rawBytes instanceof Uint8Array ? Array.from(rawBytes) : (Array.isArray(rawBytes) ? rawBytes : Array.from(_toUint8Array(rawBytes)));
        return await invokeDesktopExt(alias, method, [arr, safeName]);
      }
      const bytes = _toUint8Array(rawBytes);
      if (!bytes.length) {
        throw new Error('bad_request: empty PDF bytes');
      }
      const blob = new Blob([bytes], { type: 'application/pdf' });
      const url = URL.createObjectURL(blob);
      if (method === 'save_or_download') {
        const a = document.createElement('a');
        a.href = url;
        a.download = safeName;
        a.rel = 'noopener';
        document.body.appendChild(a);
        a.click();
        a.remove();
        setTimeout(() => URL.revokeObjectURL(url), 10000);
        return true;
      }
      if (method === 'print_or_preview') {
        const win = window.open(url, '_blank', 'noopener,noreferrer');
        if (win) {
          setTimeout(() => { try { win.focus(); } catch (_) {} }, 250);
          setTimeout(() => URL.revokeObjectURL(url), 60000);
          return true;
        }
        // Popup-blocker fallback: hidden iframe print
        const iframe = document.createElement('iframe');
        iframe.style.position = 'fixed';
        iframe.style.right = '0';
        iframe.style.bottom = '0';
        iframe.style.width = '0';
        iframe.style.height = '0';
        iframe.style.border = '0';
        iframe.src = url;
        iframe.onload = () => {
          try { iframe.contentWindow.focus(); iframe.contentWindow.print(); } catch (_) {}
          setTimeout(() => { iframe.remove(); URL.revokeObjectURL(url); }, 60000);
        };
        document.body.appendChild(iframe);
        return true;
      }
      throw new Error('Unknown aion/pdf client action: ' + method);
    }

    function _isPngOrJpegBytes(u8) {
      if (!u8 || u8.length < 4) return false;
      if (u8[0] === 0xFF && u8[1] === 0xD8 && u8[2] === 0xFF) return true;
      return u8.length >= 8 &&
        u8[0] === 0x89 && u8[1] === 0x50 && u8[2] === 0x4E && u8[3] === 0x47 &&
        u8[4] === 0x0D && u8[5] === 0x0A && u8[6] === 0x1A && u8[7] === 0x0A;
    }

    function _decodeBase64ToUint8(b64) {
      const cleaned = String(b64 || '').replace(/\s+/g, '').replace(/-/g, '+').replace(/_/g, '/');
      const padded = cleaned.length % 4 === 0 ? cleaned : cleaned + '='.repeat(4 - (cleaned.length % 4));
      const bin = atob(padded);
      const out = new Uint8Array(bin.length);
      for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
      return out;
    }

    function _decodeDataUriToBytes(dataUri) {
      const m = /^data:([^;,]+)?(;base64)?,(.*)$/is.exec(String(dataUri || '').trim());
      if (!m) return null;
      if (m[2]) return _decodeBase64ToUint8(m[3]);
      return new TextEncoder().encode(decodeURIComponent(m[3]));
    }

    async function _transcodeImageUrlToPngBytes(srcUrl) {
      if (typeof Image === 'undefined' || typeof document === 'undefined') {
        throw new Error('logo_decode_failed: canvas unavailable to convert image to PNG');
      }
      const img = await new Promise((resolve, reject) => {
        const el = new Image();
        if (!/^(data:|blob:)/i.test(srcUrl)) el.crossOrigin = 'anonymous';
        el.onload = () => resolve(el);
        el.onerror = () => reject(new Error('logo_decode_failed: could not load image'));
        el.src = srcUrl;
      });
      const w = img.naturalWidth || img.width;
      const h = img.naturalHeight || img.height;
      if (!w || !h) {
        throw new Error('logo_decode_failed: image has zero dimensions');
      }
      const canvas = document.createElement('canvas');
      canvas.width = w;
      canvas.height = h;
      const ctx = canvas.getContext('2d');
      ctx.drawImage(img, 0, 0, w, h);
      const blob = await new Promise((resolve, reject) => {
        canvas.toBlob(b => (b ? resolve(b) : reject(new Error('logo_decode_failed: PNG encode failed'))), 'image/png');
      });
      return new Uint8Array(await blob.arrayBuffer());
    }

    async function _resolveLogoUrlToBytes(urlStr) {
      const s = String(urlStr || '').trim();
      if (!s) return null;
      if (/^data:/i.test(s)) {
        const raw = _decodeDataUriToBytes(s);
        if (raw && _isPngOrJpegBytes(raw)) return raw;
        return await _transcodeImageUrlToPngBytes(s);
      }
      if (/^(https?:\/\/|blob:|\/|\.\/|\.\.\/)/i.test(s) || !/^[a-z][a-z0-9+.-]*:/i.test(s)) {
        const resp = await fetch(s);
        if (!resp.ok) {
          throw new Error('logo_fetch_failed: HTTP ' + resp.status + ' loading ' + s);
        }
        const buf = await resp.arrayBuffer();
        const u8 = new Uint8Array(buf);
        if (_isPngOrJpegBytes(u8)) return u8;
        const mime = resp.headers.get('content-type') || 'image/png';
        const objUrl = URL.createObjectURL(new Blob([u8], { type: mime }));
        try {
          return await _transcodeImageUrlToPngBytes(objUrl);
        } finally {
          URL.revokeObjectURL(objUrl);
        }
      }
      return null;
    }

    async function _preparePdfRenderSpec(spec) {
      if (!spec || typeof spec !== 'object') return spec;
      const logo = spec.header?.logo;
      if (!logo || typeof logo !== 'object') return spec;
      const nextLogo = { ...logo };
      let changed = false;
      if (nextLogo.bytes instanceof Uint8Array && nextLogo.bytes.length > 0) {
        nextLogo.bytes = Array.from(nextLogo.bytes);
        changed = true;
      }
      const hasBytes = Array.isArray(nextLogo.bytes) && nextLogo.bytes.length > 0;
      if (!hasBytes) {
        if (nextLogo.data instanceof Uint8Array && nextLogo.data.length > 0) {
          nextLogo.bytes = Array.from(nextLogo.data);
          delete nextLogo.data;
          changed = true;
        } else if (Array.isArray(nextLogo.data) && nextLogo.data.length > 0) {
          nextLogo.bytes = nextLogo.data;
          delete nextLogo.data;
          changed = true;
        } else {
          const dataStr = typeof nextLogo.data === 'string' ? nextLogo.data.trim() : '';
          const urlStr = typeof nextLogo.url === 'string' ? nextLogo.url.trim() : '';
          if (dataStr) {
            if (/^(data:|https?:\/\/|blob:|\/|\.\/|\.\.\/)/i.test(dataStr)) {
              const u8 = await _resolveLogoUrlToBytes(dataStr);
              if (u8 && u8.length > 0) {
                nextLogo.bytes = Array.from(u8);
                delete nextLogo.data;
                changed = true;
              }
            } else {
              try {
                const u8 = _decodeBase64ToUint8(dataStr);
                if (_isPngOrJpegBytes(u8)) {
                  nextLogo.bytes = Array.from(u8);
                  delete nextLogo.data;
                  changed = true;
                }
              } catch (_) {}
            }
          } else if (urlStr) {
            const u8 = await _resolveLogoUrlToBytes(urlStr);
            if (u8 && u8.length > 0) {
              nextLogo.bytes = Array.from(u8);
              delete nextLogo.url;
              changed = true;
            }
          }
        }
      }
      if (!changed) return spec;
      return { ...spec, header: { ...spec.header, logo: nextLogo } };
    }

    const __AION_OFFLINE_CACHE_PREFIX = 'aion_off_c:';
    const __AION_OFFLINE_QUEUE_PREFIX = 'aion_off_q:';
    const __AION_OFFLINE_IDB_NAME = 'aion_offline_db';
    const __AION_OFFLINE_IDB_STORE = 'kv';
    const __AION_OFFLINE_LS_LIMIT = 240000;
    let __aionOfflineIdbPromise = null;

    function _offlineOpenIdb() {
      if (__aionOfflineIdbPromise) return __aionOfflineIdbPromise;
      __aionOfflineIdbPromise = new Promise((resolve) => {
        if (typeof indexedDB === 'undefined') { resolve(null); return; }
        try {
          const req = indexedDB.open(__AION_OFFLINE_IDB_NAME, 1);
          req.onupgradeneeded = () => {
            const db = req.result;
            if (!db.objectStoreNames.contains(__AION_OFFLINE_IDB_STORE)) {
              db.createObjectStore(__AION_OFFLINE_IDB_STORE);
            }
          };
          req.onsuccess = () => resolve(req.result);
          req.onerror = () => resolve(null);
        } catch (_) {
          resolve(null);
        }
      });
      return __aionOfflineIdbPromise;
    }

    async function _offlineIdbGet(key) {
      const db = await _offlineOpenIdb();
      if (!db) return null;
      return new Promise((resolve) => {
        try {
          const tx = db.transaction(__AION_OFFLINE_IDB_STORE, 'readonly');
          const req = tx.objectStore(__AION_OFFLINE_IDB_STORE).get(key);
          req.onsuccess = () => resolve(typeof req.result === 'string' ? req.result : null);
          req.onerror = () => resolve(null);
        } catch (_) {
          resolve(null);
        }
      });
    }

    async function _offlineIdbSet(key, value) {
      const db = await _offlineOpenIdb();
      if (!db) return false;
      return new Promise((resolve) => {
        try {
          const tx = db.transaction(__AION_OFFLINE_IDB_STORE, 'readwrite');
          tx.objectStore(__AION_OFFLINE_IDB_STORE).put(value, key);
          tx.oncomplete = () => resolve(true);
          tx.onerror = () => resolve(false);
        } catch (_) {
          resolve(false);
        }
      });
    }

    async function _offlineIdbDel(key) {
      const db = await _offlineOpenIdb();
      if (!db) return false;
      return new Promise((resolve) => {
        try {
          const tx = db.transaction(__AION_OFFLINE_IDB_STORE, 'readwrite');
          tx.objectStore(__AION_OFFLINE_IDB_STORE).delete(key);
          tx.oncomplete = () => resolve(true);
          tx.onerror = () => resolve(false);
        } catch (_) {
          resolve(false);
        }
      });
    }

    async function _offlineIdbClearPrefix(prefix) {
      const db = await _offlineOpenIdb();
      if (!db) return false;
      return new Promise((resolve) => {
        try {
          const tx = db.transaction(__AION_OFFLINE_IDB_STORE, 'readwrite');
          const store = tx.objectStore(__AION_OFFLINE_IDB_STORE);
          const req = store.openCursor();
          req.onsuccess = (ev) => {
            const cursor = ev.target.result;
            if (cursor) {
              if (String(cursor.key).startsWith(prefix)) cursor.delete();
              cursor.continue();
            }
          };
          tx.oncomplete = () => resolve(true);
          tx.onerror = () => resolve(false);
        } catch (_) {
          resolve(false);
        }
      });
    }

    function _offlineSanitizeCid(cid) {
      return encodeURIComponent(String(cid || 'default').trim() || 'default');
    }

    function _offlineCacheKey(cid, key) {
      return __AION_OFFLINE_CACHE_PREFIX + _offlineSanitizeCid(cid) + ':' + encodeURIComponent(String(key || ''));
    }

    function _offlineQueueKey(cid) {
      return __AION_OFFLINE_QUEUE_PREFIX + _offlineSanitizeCid(cid);
    }

    async function _offlineKvSet(storageKey, rawStr) {
      const val = String(rawStr ?? '');
      if (val.length > __AION_OFFLINE_LS_LIMIT) {
        const idbOk = await _offlineIdbSet(storageKey, val);
        if (idbOk) {
          try { localStorage.setItem(storageKey, '__AION_IDB__'); } catch (_) {}
          return true;
        }
      }
      try {
        localStorage.setItem(storageKey, val);
        await _offlineIdbDel(storageKey);
        return true;
      } catch (_) {
        const idbOk = await _offlineIdbSet(storageKey, val);
        if (idbOk) {
          try { localStorage.setItem(storageKey, '__AION_IDB__'); } catch (_) {}
        }
        return idbOk;
      }
    }

    async function _offlineKvGet(storageKey) {
      let lsVal = null;
      try { lsVal = localStorage.getItem(storageKey); } catch (_) {}
      if (lsVal === '__AION_IDB__') {
        return (await _offlineIdbGet(storageKey)) ?? '';
      }
      if (lsVal !== null && lsVal !== undefined) return lsVal;
      return (await _offlineIdbGet(storageKey)) ?? '';
    }

    async function _offlineKvDel(storageKey) {
      try { localStorage.removeItem(storageKey); } catch (_) {}
      await _offlineIdbDel(storageKey);
      return true;
    }

    async function _offlineKvClearPrefix(prefix) {
      try {
        const toDel = [];
        for (let i = 0; i < localStorage.length; i++) {
          const k = localStorage.key(i);
          if (k && k.startsWith(prefix)) toDel.push(k);
        }
        for (const k of toDel) localStorage.removeItem(k);
      } catch (_) {}
      await _offlineIdbClearPrefix(prefix);
      return true;
    }

    async function _offlineReadQueueWeb(cid) {
      const raw = await _offlineKvGet(_offlineQueueKey(cid));
      if (!raw) return [];
      try {
        const parsed = JSON.parse(raw);
        return Array.isArray(parsed) ? parsed : [];
      } catch (_) {
        return [];
      }
    }

    async function _offlineWriteQueueWeb(cid, items) {
      if (!Array.isArray(items) || items.length === 0) {
        return await _offlineKvDel(_offlineQueueKey(cid));
      }
      return await _offlineKvSet(_offlineQueueKey(cid), JSON.stringify(items));
    }

    async function invokeBuiltInOfflineExt(alias, method, evArgs) {
      if (method === 'is_online') {
        return typeof navigator !== 'undefined' ? Boolean(navigator.onLine) : true;
      }
      const useDesktopIpc = Boolean(window.__AION_DESKTOP_IPC__?.url);
      if (method !== 'queue_drain' && useDesktopIpc) {
        return await invokeDesktopExt(alias, method, evArgs);
      }
      const cid = String(evArgs[0] ?? '').trim() || 'default';
      if (method === 'cache_set') {
        const key = String(evArgs[1] ?? '');
        const val = String(evArgs[2] ?? '');
        if (!key) return false;
        return await _offlineKvSet(_offlineCacheKey(cid, key), val);
      }
      if (method === 'cache_get') {
        const key = String(evArgs[1] ?? '');
        if (!key) return '';
        return await _offlineKvGet(_offlineCacheKey(cid, key));
      }
      if (method === 'cache_del') {
        const key = String(evArgs[1] ?? '');
        if (!key) return false;
        return await _offlineKvDel(_offlineCacheKey(cid, key));
      }
      if (method === 'cache_clear') {
        return await _offlineKvClearPrefix(__AION_OFFLINE_CACHE_PREFIX + _offlineSanitizeCid(cid) + ':');
      }
      if (method === 'queue_push') {
        const id = String(evArgs[1] ?? '').trim() || ('q_' + Date.now() + '_' + Math.random().toString(36).slice(2, 8));
        const httpMethod = String(evArgs[2] ?? 'POST').trim().toUpperCase();
        const path = String(evArgs[3] ?? '').trim();
        const payloadB64 = String(evArgs[4] ?? '');
        const contentType = String(evArgs[5] ?? '').trim() || 'application/x-protobuf';
        if (!path) throw new Error('bad_request: queue_push requires path');
        const item = {
          id,
          cid,
          method: httpMethod,
          path,
          payload_b64: payloadB64,
          content_type: contentType,
          created_at: new Date().toISOString(),
          retries: 0,
          last_error: ''
        };
        const q = await _offlineReadQueueWeb(cid);
        q.push(item);
        await _offlineWriteQueueWeb(cid, q);
        return item;
      }
      if (method === 'queue_list') {
        return await _offlineReadQueueWeb(cid);
      }
      if (method === 'queue_count') {
        return (await _offlineReadQueueWeb(cid)).length;
      }
      if (method === 'queue_remove') {
        const id = String(evArgs[1] ?? '');
        const q = await _offlineReadQueueWeb(cid);
        const next = q.filter(it => it && it.id !== id);
        await _offlineWriteQueueWeb(cid, next);
        return next.length !== q.length;
      }
      if (method === 'queue_fail') {
        const id = String(evArgs[1] ?? '');
        const errMsg = String(evArgs[2] ?? '');
        const q = await _offlineReadQueueWeb(cid);
        let found = false;
        const next = q.map(it => {
          if (it && it.id === id) {
            found = true;
            return { ...it, retries: (Number(it.retries) || 0) + 1, last_error: errMsg };
          }
          return it;
        });
        if (found) await _offlineWriteQueueWeb(cid, next);
        return found;
      }
      if (method === 'queue_clear') {
        return await _offlineKvDel(_offlineQueueKey(cid));
      }
      if (method === 'queue_drain') {
        const baseUrl = String(evArgs[1] ?? '').replace(/\/+$/, '');
        const token = String(evArgs[2] ?? '');
        const cindx = String(evArgs[3] ?? '0');
        const queue = useDesktopIpc
          ? (await invokeDesktopExt(alias, 'queue_list', [cid])) || []
          : await _offlineReadQueueWeb(cid);
        let processed = 0;
        let succeeded = 0;
        let failed = 0;
        let conflicts = 0;
        const markFail = async (id, msg) => {
          if (useDesktopIpc) await invokeDesktopExt(alias, 'queue_fail', [cid, id, msg]);
          else await invokeBuiltInOfflineExt(alias, 'queue_fail', [cid, id, msg]);
        };
        const markRemove = async (id) => {
          if (useDesktopIpc) await invokeDesktopExt(alias, 'queue_remove', [cid, id]);
          else await invokeBuiltInOfflineExt(alias, 'queue_remove', [cid, id]);
        };
        for (const item of queue) {
          if (!item || !item.id || !item.path) continue;
          if (typeof navigator !== 'undefined' && !navigator.onLine) {
            failed++;
            await markFail(item.id, 'Sin conexión');
            break;
          }
          processed++;
          const m = String(item.method || 'POST').toUpperCase();
          const url = baseUrl + (String(item.path).startsWith('/') ? item.path : ('/' + item.path));
          const headers = {
            'Accept': 'application/json',
            'Cindx': cindx
          };
          if (token) {
            headers['Authorization'] = 'Bearer ' + token;
            headers['tokenID'] = token;
          }
          let body = undefined;
          if (m !== 'GET' && m !== 'DELETE' && item.payload_b64) {
            headers['Content-Type'] = item.content_type || 'application/x-protobuf';
            body = _decodeBase64ToUint8(item.payload_b64);
          }
          try {
            const resp = await fetch(url, { method: m, headers, body });
            if (resp.ok) {
              await markRemove(item.id);
              succeeded++;
            } else if (resp.status === 401 || resp.status === 403) {
              let msg = 'HTTP ' + resp.status + ' (permiso denegado)';
              try {
                const errJson = await resp.json();
                if (errJson?.error) msg = 'HTTP ' + resp.status + ': ' + errJson.error;
              } catch (_) {}
              await markFail(item.id, msg);
              conflicts++;
            } else if (resp.status >= 400 && resp.status < 500) {
              let msg = 'HTTP ' + resp.status + ' (conflicto)';
              try {
                const errJson = await resp.json();
                if (errJson?.error) msg = 'HTTP ' + resp.status + ': ' + errJson.error;
              } catch (_) {}
              await markFail(item.id, msg);
              conflicts++;
            } else {
              await markFail(item.id, 'HTTP ' + resp.status);
              failed++;
              break;
            }
          } catch (err) {
            await markFail(item.id, String(err?.message || err || 'network_error'));
            failed++;
            break;
          }
        }
        const remainingItems = useDesktopIpc
          ? (await invokeDesktopExt(alias, 'queue_list', [cid])) || []
          : await _offlineReadQueueWeb(cid);
        return {
          processed,
          succeeded,
          failed,
          conflicts,
          remaining: remainingItems.length,
          items: remainingItems
        };
      }
      throw new Error('Unknown aion/offline method: ' + method);
    }

    async function invokeClientExt(alias, method, evArgs) {
      const moduleId = resolveExtModuleId(alias);
      if (!moduleId) return null;
      if (moduleId === 'aion/ws') {
        return await invokeBuiltInWsExt(method, evArgs);
      }
      if (moduleId === 'aion/offline') {
        return await invokeBuiltInOfflineExt(alias, method, evArgs);
      }
      if (moduleId === 'aion/pdf' && (method === 'save_or_download' || method === 'print_or_preview')) {
        return await invokeBuiltInPdfAction(alias, method, evArgs);
      }
      if (moduleId === 'aion/pdf' && method === 'render_document' && evArgs.length > 0) {
        evArgs = [await _preparePdfRenderSpec(evArgs[0]), ...evArgs.slice(1)];
      }
      const globalImpl = window.__AION_EXT__?.[moduleId] || window.__AION_EXT__?.[alias];
      if (globalImpl && typeof globalImpl[method] === 'function') {
        return await globalImpl[method](...evArgs, bundle?.clientEnv || {});
      }
      const pluginInfo = bundle?.extPlugins?.[alias];
      if (pluginInfo?.entry) {
        let mod = __aionWebExtModuleCache.get(pluginInfo.entry);
        if (!mod) {
          mod = await import(new URL(pluginInfo.entry, location.href).href);
          __aionWebExtModuleCache.set(pluginInfo.entry, mod);
        }
        const fn = mod[method] || mod.default?.[method];
        if (typeof fn === 'function') {
          return await fn(...evArgs, bundle?.clientEnv || {});
        }
      }
      if (pluginInfo?.clientWasm && pluginInfo?.wasmUrl) {
        return await invokeWasmClientExt(pluginInfo.wasmUrl, method, evArgs);
      }
      if (window.__AION_DESKTOP_IPC__?.url) {
        return await invokeDesktopExt(alias, method, evArgs);
      }
      if (moduleId === 'aion/desktop' && (method === 'open_file' || method === 'open_files')) {
        return await aionPickFiles(evArgs[1], method === 'open_files');
      }
      throw new Error('Client #EXT `' + moduleId + '` has no web runtime loaded');
    }

    function _pbWriteVarint(out, n) {
      let raw;
      if (typeof n === 'bigint') {
        raw = n;
      } else if (typeof n === 'string' && /^-?\d+$/.test(n.trim())) {
        raw = BigInt(n.trim());
      } else {
        raw = BigInt(Math.trunc(Number(n) || 0));
      }
      let v = BigInt.asUintN(64, raw);
      while (v >= 0x80n) { out.push(Number((v & 0x7fn) | 0x80n)); v >>= 7n; }
      out.push(Number(v));
    }
    function _pbReadVarintBigInt(buf, pos) {
      let res = 0n, shift = 0n;
      while (pos < buf.length) {
        const b = BigInt(buf[pos++]);
        res |= (b & 0x7fn) << shift;
        if ((b & 0x80n) === 0n) break;
        shift += 7n;
      }
      return [res, pos];
    }
    function _pbReadVarint(buf, pos) {
      const [res, next] = _pbReadVarintBigInt(buf, pos);
      return [Number(res), next];
    }
    function _pbIsOpt(ty) {
      return !!(ty && typeof ty === 'object' && (ty.opt || ty.Opt));
    }
    function _pbUnwrapOpt(ty) {
      let cur = ty;
      while (cur && typeof cur === 'object' && (cur.opt || cur.Opt)) cur = cur.opt || cur.Opt;
      return cur;
    }
    function _pbPrim(ty) {
      const t = _pbUnwrapOpt(ty);
      return typeof t === 'string' ? t.toLowerCase() : '';
    }
    function _pbEnumRef(ty) {
      const t = _pbUnwrapOpt(ty);
      return (t && typeof t === 'object') ? (t.enum_ref || t.EnumRef || null) : null;
    }
    function _pbModelRef(ty) {
      ty = _pbUnwrapOpt(ty);
      return (ty && typeof ty === 'object') ? (ty.model_ref || ty.ModelRef || null) : null;
    }
    function _pbListType(ty) {
      ty = _pbUnwrapOpt(ty);
      return (ty && typeof ty === 'object') ? (ty.list || ty.List || null) : null;
    }
    function _pbMapType(ty) {
      const t = _pbUnwrapOpt(ty);
      if (t && typeof t === 'object') {
        const m = t.map || t.Map;
        if (Array.isArray(m) && m.length === 2) return m;
      }
      return null;
    }
    function _pbFieldTag(f, idx) {
      if (f && Array.isArray(f.constraints)) {
        for (const c of f.constraints) {
          if (c && c.key === 'tag' && c.value) {
            const k = c.value.kind || c.value;
            const n = typeof k === 'number' ? k : (typeof k?.Int === 'number' ? k.Int : (typeof k?.int === 'number' ? k.int : null));
            if (typeof n === 'number' && n > 0) return n;
          }
        }
      }
      return idx + 1;
    }
    function _pbResolveFields(typeRef, nodeMap) {
      if (!typeRef) return [];
      if (Array.isArray(typeRef)) return typeRef;
      if (typeRef.out_kind === 'fields' && Array.isArray(typeRef.value)) return typeRef.value;
      if (typeRef.out_kind === 'model_ref' && nodeMap?.[typeRef.value]?.fields) return nodeMap[typeRef.value].fields;
      if (typeof typeRef === 'string' && nodeMap?.[typeRef]?.fields) return nodeMap[typeRef].fields;
      return [];
    }
    function _pbEncodeField(out, tag, ty, val, nodeMap, enc) {
      if (val === undefined || val === null) return;
      const u = _pbUnwrapOpt(ty);
      const prim = _pbPrim(u);
      const enumRef = _pbEnumRef(u);
      const modelRef = _pbModelRef(u);
      const listTy = _pbListType(u);
      const mapTy = _pbMapType(u);
      if (prim === 'i32' || prim === 'u32' || prim === 'i64' || prim === 'u64' || prim === 'bool') {
        _pbWriteVarint(out, (BigInt(tag) << 3n) | 0n);
        _pbWriteVarint(out, prim === 'bool' ? (val ? 1n : 0n) : val);
      } else if (prim === 'f64') {
        _pbWriteVarint(out, (BigInt(tag) << 3n) | 1n);
        const dv = new DataView(new ArrayBuffer(8));
        dv.setFloat64(0, Number(val) || 0, true);
        for (let j = 0; j < 8; j++) out.push(dv.getUint8(j));
      } else if (prim === 'bytes') {
        const bytes = val instanceof Uint8Array ? val : (Array.isArray(val) ? new Uint8Array(val) : enc.encode(String(val)));
        _pbWriteVarint(out, (BigInt(tag) << 3n) | 2n);
        _pbWriteVarint(out, bytes.length);
        for (const b of bytes) out.push(b);
      } else if (prim === 'str' || prim === 'ts' || enumRef) {
        const bytes = enc.encode(String(val));
        _pbWriteVarint(out, (BigInt(tag) << 3n) | 2n);
        _pbWriteVarint(out, bytes.length);
        for (const b of bytes) out.push(b);
      } else if (modelRef) {
        const sub = encodeProtoMessage(val, modelRef, nodeMap);
        _pbWriteVarint(out, (BigInt(tag) << 3n) | 2n);
        _pbWriteVarint(out, sub.length);
        for (const b of sub) out.push(b);
      } else if (mapTy && val && typeof val === 'object') {
        const [kTy, vTy] = mapTy;
        for (const [k, v] of Object.entries(val)) {
          const entry = [];
          _pbEncodeField(entry, 1, kTy, k, nodeMap, enc);
          if (v !== undefined && v !== null) _pbEncodeField(entry, 2, vTy, v, nodeMap, enc);
          _pbWriteVarint(out, (BigInt(tag) << 3n) | 2n);
          _pbWriteVarint(out, entry.length);
          for (const b of entry) out.push(b);
        }
      } else if (listTy && Array.isArray(val)) {
        for (const el of val) {
          _pbEncodeField(out, tag, listTy, el, nodeMap, enc);
        }
      }
    }
    function encodeProtoMessage(obj, fields, nodeMap) {
      const out = [];
      const enc = new TextEncoder();
      const flds = _pbResolveFields(fields, nodeMap);
      for (let i = 0; i < flds.length; i++) {
        const f = flds[i];
        const tag = _pbFieldTag(f, i);
        const val = obj ? obj[f.name] : undefined;
        if (val === undefined || val === null) continue;
        _pbEncodeField(out, tag, f.ty, val, nodeMap, enc);
      }
      return new Uint8Array(out);
    }
    function _pbDecodeVarintVal(ty, rawBigInt) {
      const prim = _pbPrim(ty);
      if (prim === 'bool') return rawBigInt !== 0n;
      if (prim === 'u32') return Number(BigInt.asUintN(32, rawBigInt));
      if (prim === 'i64' || prim === 'ts') {
        const signed = BigInt.asIntN(64, rawBigInt);
        return (signed >= -9007199254740991n && signed <= 9007199254740991n) ? Number(signed) : signed.toString();
      }
      if (prim === 'u64') {
        return rawBigInt <= 9007199254740991n ? Number(rawBigInt) : rawBigInt.toString();
      }
      return Number(BigInt.asIntN(32, rawBigInt));
    }
    function _pbDefaultVal(ty) {
      const prim = _pbPrim(ty);
      if (prim === 'i32' || prim === 'u32' || prim === 'i64' || prim === 'u64' || prim === 'f64') return 0;
      if (prim === 'bool') return false;
      if (prim === 'str' || prim === 'ts' || _pbEnumRef(ty)) return '';
      if (prim === 'bytes' || _pbListType(ty)) return [];
      if (_pbMapType(ty) || _pbModelRef(ty)) return {};
      return null;
    }
    function decodeProtoMessage(u8, fields, nodeMap) {
      const dec = new TextDecoder();
      const flds = _pbResolveFields(fields, nodeMap);
      const res = {};
      const byTag = {};
      for (let i = 0; i < flds.length; i++) {
        const f = flds[i];
        byTag[_pbFieldTag(f, i)] = f;
        if (_pbIsOpt(f.ty)) continue;
        if (_pbListType(f.ty)) res[f.name] = [];
        else if (_pbMapType(f.ty)) res[f.name] = {};
        else if (_pbModelRef(f.ty)) continue;
        else {
          const def = _pbDefaultVal(f.ty);
          if (def !== null) res[f.name] = def;
        }
      }
      let pos = 0;
      while (pos < u8.length) {
        let keyBig;
        [keyBig, pos] = _pbReadVarintBigInt(u8, pos);
        const fieldNum = Number(keyBig >> 3n);
        const wireType = Number(keyBig & 7n);
        const f = byTag[fieldNum];
        if (wireType === 0) {
          let vBig; [vBig, pos] = _pbReadVarintBigInt(u8, pos);
          if (f) {
            const listTy = _pbListType(f.ty);
            if (listTy) {
              if (!Array.isArray(res[f.name])) res[f.name] = [];
              res[f.name].push(_pbDecodeVarintVal(listTy, vBig));
            } else {
              res[f.name] = _pbDecodeVarintVal(f.ty, vBig);
            }
          }
        } else if (wireType === 1) {
          const dv = new DataView(u8.buffer, u8.byteOffset + pos, 8);
          const v = dv.getFloat64(0, true);
          pos += 8;
          if (f) {
            if (_pbListType(f.ty)) {
              if (!Array.isArray(res[f.name])) res[f.name] = [];
              res[f.name].push(v);
            } else {
              res[f.name] = v;
            }
          }
        } else if (wireType === 2) {
          let len; [len, pos] = _pbReadVarint(u8, pos);
          const slice = u8.subarray(pos, pos + len);
          pos += len;
          if (f) {
            const listTy = _pbListType(f.ty);
            const mapTy = _pbMapType(f.ty);
            const modelRef = _pbModelRef(f.ty);
            if (mapTy) {
              const [kTy, vTy] = mapTy;
              const entry = decodeProtoMessage(slice, [
                { name: 'key', ty: kTy, constraints: [{ key: 'tag', value: { kind: { Int: 1 } } }] },
                { name: 'value', ty: vTy, constraints: [{ key: 'tag', value: { kind: { Int: 2 } } }] },
              ], nodeMap);
              const k = entry.key !== undefined ? String(entry.key) : '';
              const v = entry.value !== undefined ? entry.value : _pbDefaultVal(vTy);
              if (!res[f.name] || typeof res[f.name] !== 'object' || Array.isArray(res[f.name])) res[f.name] = {};
              res[f.name][k] = v;
            } else if (listTy) {
              if (!Array.isArray(res[f.name])) res[f.name] = [];
              const elModelRef = _pbModelRef(listTy);
              if (elModelRef) {
                res[f.name].push(decodeProtoMessage(slice, elModelRef, nodeMap));
              } else if (_pbPrim(listTy) === 'bytes') {
                res[f.name].push(Array.from(slice));
              } else {
                res[f.name].push(dec.decode(slice));
              }
            } else if (modelRef) {
              res[f.name] = decodeProtoMessage(slice, modelRef, nodeMap);
            } else if (_pbPrim(f.ty) === 'bytes') {
              res[f.name] = Array.from(slice);
            } else {
              res[f.name] = dec.decode(slice);
            }
          }
        } else if (wireType === 5) {
          const dv = new DataView(u8.buffer, u8.byteOffset + pos, 4);
          const v = dv.getFloat32(0, true);
          pos += 4;
          if (f) {
            if (_pbListType(f.ty)) {
              if (!Array.isArray(res[f.name])) res[f.name] = [];
              res[f.name].push(v);
            } else {
              res[f.name] = v;
            }
          }
        } else {
          break;
        }
      }
      return res;
    }

    async function triggerErrHandler(ui, evName, err, itemCtx) {
      const hasErr = evName !== 'err' && (ui.events || []).some(e => e.event === 'err');
      if (hasErr) {
        const errCtx = {
          ...(itemCtx || {}),
          err: {
            status: (err && typeof err.status === 'number') ? err.status : 0,
            body: (err && err.body !== undefined) ? err.body : null,
            message: String((err && err.message) ? err.message : err)
          }
        };
        await runNodeEvent(ui, 'err', errCtx);
      } else {
        showToast(aionT('error_prefix') + (err?.message || String(err)));
      }
    }

