    let bundle = null;
    let programNodeMap = Object.create(null);
    let actionMap = Object.create(null);
    let apiMap = Object.create(null);
    let srvMap = Object.create(null);
    let themeNodeCache = null;
    let signalTypes = {};
    let persistedSet = new Set();
    let dirtyPersistedSet = new Set();
    let persistTimer = null;
    let signalBatchDepth = 0;
    const batchOwnedArrays = new Set();
    const activeListControllers = new Map();
    const tplCache = new Map();
    const selOptionsCache = new Map();
    let activeScreens = {};
    let openModalIds = new Set();
    const loadedModules = new Map();
    const inFlightModules = new Map();
    const STORAGE_PREFIX = 'aion_state:' + (location.pathname || 'root') + ':';

    function aionFindDeferredModuleByEntry(targetId) {
      const mods = bundle?.deferred?.modules;
      if (!mods || !targetId) return null;
      for (const [modName, meta] of Object.entries(mods)) {
        if (meta && meta.entry === targetId) return modName;
      }
      return null;
    }

    async function aionSha256Hex(text) {
      if (typeof crypto === 'undefined' || !crypto.subtle) return null;
      const bytes = new TextEncoder().encode(text);
      const digest = await crypto.subtle.digest('SHA-256', bytes);
      return 'sha256:' + Array.from(new Uint8Array(digest)).map(b => b.toString(16).padStart(2, '0')).join('');
    }

    function aionMergeModuleChunk(modName, chunk) {
      const nodes = Array.isArray(chunk.nodes) ? chunk.nodes : [];
      const existingIds = new Set((bundle.program.nodes || []).map(n => n.id));
      const addedNodeIds = [];
      for (const n of nodes) {
        if (!n.module_id) n.module_id = modName;
        if (!existingIds.has(n.id)) {
          bundle.program.nodes.push(n);
          existingIds.add(n.id);
          addedNodeIds.push(n.id);
        }
        const k = n.kind;
        if (!k) continue;
        programNodeMap[n.id] = k;
        if (k.node_type === 'ui' || k.node_type === 'action') {
          try { Object.defineProperty(k, '_nid', { value: n.id, enumerable: false, configurable: true, writable: true }); } catch (_) {}
        }
        if (k.node_type === 'ui') indexUiNode(k);
        else if (k.node_type === 'action') actionMap[n.id] = n;
        else if (k.node_type === 'api') apiMap[n.id] = k;
        else if (k.node_type === 'srv') srvMap[n.id] = k;
      }

      const addedSignalIds = [];
      const chunkSigs = chunk.signals || {};
      for (const n of nodes) {
        if (n.kind?.node_type === 'signal' || n.kind?.node_type === 'computed') {
          if (!(n.id in signals)) {
            signals[n.id] = (n.id in chunkSigs) ? chunkSigs[n.id] : null;
            addedSignalIds.push(n.id);
          }
          if (n.kind.node_type === 'signal') {
            signalTypes[n.id] = n.kind.ty;
            if (Boolean(n.kind.sensitive)) sensitiveSet.add(n.id);
            if (Boolean(n.kind.persist) && !Boolean(n.kind.sensitive)) {
              persistedSet.add(n.id);
              try {
                const raw = localStorage.getItem(STORAGE_PREFIX + n.id);
                if (raw !== null) signals[n.id] = JSON.parse(raw);
              } catch (_) {}
            }
          }
        }
      }

      // Attach deferred module entry screen to ROUTER (prefer `deferred:true`, fallback to first ROUTER)
      const entryId = chunk.entry || bundle?.deferred?.modules?.[modName]?.entry || null;
      if (entryId) {
        const routers = (bundle.program.nodes || []).filter(n => n.kind?.node_type === 'ui' && n.kind.widget === 'ROUTER');
        const targetRouter = routers.find(r => hasUiFlag(r.kind, 'deferred')) || routers[0];
        if (targetRouter && targetRouter.kind.body?.body_kind === 'children') {
          if (!targetRouter.kind.body.value.includes(entryId)) {
            targetRouter.kind.body.value.push(entryId);
          }
        }
      }

      // Merge icons & extPlugins
      if (chunk.icons && typeof chunk.icons === 'object') {
        bundle.icons = Object.assign(bundle.icons || {}, chunk.icons);
      }
      if (chunk.extPlugins && typeof chunk.extPlugins === 'object') {
        bundle.extPlugins = Object.assign(bundle.extPlugins || {}, chunk.extPlugins);
      }

      // Merge precomputed partial Taffy layouts (for JS-only mode)
      if (chunk.layouts && bundle.layouts) {
        for (const vpKey of ['mobile', 'desktop']) {
          const dst = bundle.layouts[vpKey];
          const src = chunk.layouts[vpKey];
          if (!dst || !src) continue;
          if (src.boxes) Object.assign(dst.boxes, src.boxes);
          if (Array.isArray(src.roots)) {
            for (const r of src.roots) {
              if (!dst.roots.includes(r)) dst.roots.push(r);
            }
          }
          if (Array.isArray(src.paint_order)) {
            for (const pid of src.paint_order) {
              if (!dst.paint_order.includes(pid)) dst.paint_order.push(pid);
            }
          }
        }
      }

      if (typeof aionWasmMergeChunk === 'function') {
        aionWasmMergeChunk(chunk);
      }

      if (typeof computedGraph !== 'undefined') {
        computedGraph.programRef = null;
        computedGraph.initialized = false;
      }
      if (typeof depGraphProgramRef !== 'undefined') {
        depGraphProgramRef = null;
      }
      recomputeComputedSignals();

      loadedModules.set(modName, {
        entry: entryId,
        nodeIds: addedNodeIds,
        signalIds: addedSignalIds,
        modals: Array.isArray(chunk.modals) ? chunk.modals.slice() : [],
        depends: Array.isArray(chunk.depends) ? chunk.depends.slice() : [],
      });

      startTicks();
      startKeyShortcuts();
      if (typeof aionSyncActiveComputed === 'function') aionSyncActiveComputed();
    }

    async function aionLoadModule(modName) {
      const name = String(modName || '').trim();
      if (!name) throw Object.assign(new Error('Invalid module name'), { status: 400, code: 'E_UNKNOWN_MODULE' });
      if (loadedModules.has(name)) return true;
      if (inFlightModules.has(name)) return inFlightModules.get(name);

      const loadPromise = (async () => {
        const manifest = bundle?.deferred;
        const modMeta = manifest?.modules?.[name];
        if (!modMeta) {
          throw Object.assign(new Error('Deferred module `' + name + '` is not declared in manifest'), {
            status: 404,
            code: 'E_UNKNOWN_MODULE',
          });
        }

        // Load dependencies in topological order first
        for (const dep of (modMeta.depends || [])) {
          await aionLoadModule(dep);
        }

        const baseTpl = manifest?.loader?.baseUrl || '/api/aion/modules/{module}';
        const url = baseTpl.replace('{module}', encodeURIComponent(name));
        const headers = { 'Accept': 'application/json' };
        if (bundle?.buildHash) headers['X-Aion-Build'] = bundle.buildHash;
        const rawHeaders = manifest?.loader?.headers || {};
        for (const [hk, hv] of Object.entries(rawHeaders)) {
          headers[hk] = resolveText(String(hv), null);
        }

        const resp = await fetch(url, { method: 'GET', headers, credentials: 'same-origin' });
        if (!resp.ok) {
          if (resp.status === 409 && typeof checkForNewVersion === 'function') {
            checkForNewVersion();
          }
          const code = resp.status === 403 ? 'E_MODULE_FORBIDDEN'
            : resp.status === 401 ? 'E_MODULE_UNAUTHORIZED'
            : resp.status === 409 ? 'E_MODULE_VERSION_MISMATCH'
            : 'E_MODULE_FETCH';
          throw Object.assign(new Error('Failed to load module `' + name + '` (HTTP ' + resp.status + ')'), {
            status: resp.status,
            code,
          });
        }

        const rawText = await resp.text();
        if (modMeta.sha256 && modMeta.sha256.startsWith('sha256:')) {
          const actualHash = await aionSha256Hex(rawText);
          if (actualHash && actualHash !== modMeta.sha256) {
            throw Object.assign(new Error('Integrity check failed for module `' + name + '`'), {
              status: 409,
              code: 'E_MODULE_INTEGRITY',
            });
          }
        }

        const chunk = JSON.parse(rawText);
        if (bundle?.buildHash && chunk?.buildHash && chunk.buildHash !== bundle.buildHash) {
          if (typeof checkForNewVersion === 'function') checkForNewVersion();
          throw Object.assign(new Error('Build version mismatch for module `' + name + '`'), {
            status: 409,
            code: 'E_MODULE_VERSION_MISMATCH',
          });
        }

        aionMergeModuleChunk(name, chunk);
        return true;
      })();

      inFlightModules.set(name, loadPromise);
      try {
        return await loadPromise;
      } finally {
        inFlightModules.delete(name);
      }
    }

    function aionUnloadModule(modName, clearPersist) {
      const name = String(modName || '').trim();
      const info = loadedModules.get(name);
      if (!info) return false;

      const nodeSet = new Set(info.nodeIds);
      const sigSet = new Set(info.signalIds);

      bundle.program.nodes = (bundle.program.nodes || []).filter(n => !nodeSet.has(n.id) && n.module_id !== name);
      for (const nid of nodeSet) {
        delete programNodeMap[nid];
        delete actionMap[nid];
        delete apiMap[nid];
        delete srvMap[nid];
        openModalIds.delete(nid);
      }

      // Detach entry screen from ROUTER and reset activeScreen if it was inside this module
      for (const n of (bundle.program.nodes || [])) {
        if (n.kind?.node_type === 'ui' && n.kind.widget === 'ROUTER') {
          if (n.kind.body?.body_kind === 'children') {
            n.kind.body.value = n.kind.body.value.filter(id => !nodeSet.has(id));
          }
          if (nodeSet.has(activeScreens[n.id])) {
            const initArg = getUiArg(n.kind, 'initial', 0);
            activeScreens[n.id] = initArg || (n.kind.body?.value?.[0] ?? null);
          }
        }
      }

      // Purge layouts
      if (bundle.layouts) {
        for (const vpKey of ['mobile', 'desktop']) {
          const lay = bundle.layouts[vpKey];
          if (!lay) continue;
          if (lay.boxes) {
            for (const nid of nodeSet) delete lay.boxes[nid];
          }
          if (Array.isArray(lay.roots)) lay.roots = lay.roots.filter(id => !nodeSet.has(id));
          if (Array.isArray(lay.paint_order)) lay.paint_order = lay.paint_order.filter(id => !nodeSet.has(id));
        }
      }

      // Purge signals from reactive store
      for (const sid of sigSet) {
        delete signals[sid];
        delete signalTypes[sid];
        persistedSet.delete(sid);
        sensitiveSet.delete(sid);
        dirtyPersistedSet.delete(sid);
        if (clearPersist) {
          try { localStorage.removeItem(STORAGE_PREFIX + sid); } catch (_) {}
        }
      }

      if (typeof aionWasmUnloadModule === 'function') {
        aionWasmUnloadModule(name);
      }

      loadedModules.delete(name);
      if (typeof computedGraph !== 'undefined') {
        computedGraph.programRef = null;
        computedGraph.initialized = false;
      }
      if (typeof depGraphProgramRef !== 'undefined') {
        depGraphProgramRef = null;
      }
      recomputeComputedSignals();
      startTicks();
      startKeyShortcuts();
      if (typeof aionSyncActiveComputed === 'function') aionSyncActiveComputed();
      renderStage(true);
      return true;
    }

    function aionUnloadAllModules(clearPersist) {
      const names = Array.from(loadedModules.keys());
      for (const name of names) {
        aionUnloadModule(name, clearPersist);
      }
      if (typeof aionWasmUnloadAllModules === 'function') {
        aionWasmUnloadAllModules();
      }
      return names.length > 0;
    }

    function indexUiNode(ui) {
      if (!ui || ui._indexed) return ui;
      const named = Object.create(null);
      const pos = [];
      const flags = new Set();
      for (const a of (ui.args || [])) {
        if (!a) continue;
        if (a.arg_kind === 'named' && a.value?.key) {
          const k = a.value.key;
          const inner = a.value.value;
          named[k] = inner;
          if (!inner) {
            flags.add(k);
          } else if (inner.arg_kind === 'bool') {
            if (inner.value) flags.add(k);
          } else if (inner.arg_kind === 'ident') {
            if (inner.value === 'true' || inner.value === 'on') flags.add(k);
          } else if (inner.arg_kind === 'int') {
            if (inner.value !== 0) flags.add(k);
          } else {
            flags.add(k);
          }
        } else {
          pos.push(a);
          if (a.arg_kind === 'ident' && typeof a.value === 'string') flags.add(a.value);
        }
      }
      ui._named = named;
      ui._pos = pos;
      ui._flags = flags;
      ui._indexed = true;
      return ui;
    }

    function initProgramCaches() {
      if (typeof aionBeforeInitProgramCaches === 'function') aionBeforeInitProgramCaches();
      programNodeMap = Object.create(null);
      actionMap = Object.create(null);
      apiMap = Object.create(null);
      srvMap = Object.create(null);
      themeNodeCache = null;
      tplCache.clear();
      for (const n of (bundle?.program?.nodes || [])) {
        const k = n.kind;
        if (!k) continue;
        programNodeMap[n.id] = k;
        if (k.node_type === 'ui' || k.node_type === 'action') { try { Object.defineProperty(k, '_nid', { value: n.id, enumerable: false, configurable: true, writable: true }); } catch (_) {} }
        if (k.node_type === 'ui') indexUiNode(k);
        else if (k.node_type === 'action') actionMap[n.id] = n;
        else if (k.node_type === 'api') apiMap[n.id] = k;
        else if (k.node_type === 'srv') srvMap[n.id] = k;
        else if (k.node_type === 'theme' && !themeNodeCache) themeNodeCache = k;
      }
    }

    function getMutableSignalArray(sigId) {
      const cur = signals[sigId];
      if (signalBatchDepth > 0 && batchOwnedArrays.has(sigId) && Array.isArray(cur)) {
        return cur;
      }
      const copy = Array.isArray(cur) ? cur.slice() : [];
      if (signalBatchDepth > 0) batchOwnedArrays.add(sigId);
      return copy;
    }

    function defaultValForSignal(sigId) {
      const ty = signalTypes[sigId];
      if (ty === 'Str') return '';
      if (ty === 'Bool') return false;
      if (ty === 'I32' || ty === 'I64' || ty === 'U64' || ty === 'F64' || ty === 'Ts') return 0;
      if (ty && typeof ty === 'object') {
        if ('Opt' in ty) return null;
        if ('List' in ty) return [];
        if ('Map' in ty || 'ModelRef' in ty || 'ExtType' in ty) return {};
      }
      return null;
    }

    let sensitiveSet = new Set();
    function initPersisted() {
      sensitiveSet.clear();
      for (const n of bundle.program.nodes) {
        if (n.kind?.node_type === 'signal') {
          signalTypes[n.id] = n.kind.ty;
          if (Boolean(n.kind.sensitive)) sensitiveSet.add(n.id);
          if (Boolean(n.kind.persist) && !Boolean(n.kind.sensitive)) {
            persistedSet.add(n.id);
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

    function aionIdbPut(key, val) {
      try {
        if (typeof indexedDB === 'undefined') return;
        const req = indexedDB.open('aion_persist_db', 1);
        req.onupgradeneeded = () => {
          const db = req.result;
          if (!db.objectStoreNames.contains('signals')) db.createObjectStore('signals');
        };
        req.onsuccess = () => {
          try {
            const tx = req.result.transaction('signals', 'readwrite');
            tx.objectStore('signals').put(val, key);
          } catch (_) {}
        };
      } catch (_) {}
    }

    function flushPersisted() {
      if (persistTimer) {
        clearTimeout(persistTimer);
        persistTimer = null;
      }
      if (dirtyPersistedSet.size === 0) return;
      for (const id of dirtyPersistedSet) {
        const key = STORAGE_PREFIX + id;
        try {
          const raw = JSON.stringify(signals[id]);
          if (raw && raw.length > 262144) {
            aionIdbPut(key, signals[id]);
            try { localStorage.removeItem(key); } catch (_) {}
          } else {
            localStorage.setItem(key, raw);
          }
        } catch (_) {
          aionIdbPut(key, signals[id]);
        }
      }
      dirtyPersistedSet.clear();
    }

    function scheduleSavePersisted() {
      if (dirtyPersistedSet.size === 0 || persistTimer) return;
      persistTimer = setTimeout(() => {
        persistTimer = null;
        flushPersisted();
      }, 150);
    }

    function savePersisted() {
      scheduleSavePersisted();
    }

    if (typeof window !== 'undefined' && typeof window.addEventListener === 'function') {
      window.addEventListener('pagehide', flushPersisted);
    }
    if (typeof document !== 'undefined' && typeof document.addEventListener === 'function') {
      document.addEventListener('visibilitychange', () => {
        if (document.visibilityState === 'hidden') flushPersisted();
      });
    }

    function coerceVal(sigId, rawVal) {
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

    function getUiNamedRaw(ui, name) {
      if (!ui || !name) return undefined;
      if (ui._indexed) return ui._named[name];
      const named = (ui.args || []).find(a => a?.arg_kind === 'named' && a.value?.key === name);
      return named?.value?.value;
    }

    function getUiArg(ui, name, posIndex) {
      if (!ui) return undefined;
      if (ui._indexed) {
        if (name && ui._named[name] !== undefined) return ui._named[name]?.value;
        if (posIndex !== undefined && posIndex !== null && posIndex < ui._pos.length) return ui._pos[posIndex]?.value;
        return undefined;
      }
      const args = ui.args || [];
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
      if (!ui || !name) return false;
      if (ui._indexed) return ui._flags.has(name);
      const args = ui.args || [];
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

    function applyBorderStyle(el, borderVal, borderW, itemCtx) {
      const resolved = resolveColor(borderVal, null, itemCtx);
      if (!resolved) return;
      const s = String(resolved).trim();
      if (!s) return;
      const bw = (borderW !== undefined && borderW !== null) ? Number(borderW) : 1;
      el.style.border = s.startsWith('#') || s.startsWith('rgb') ? ((bw > 0 ? bw : 1) + 'px solid ' + s) : s;
      el.style.boxSizing = 'border-box';
    }

    function applySurfaceBg(el, bg, bgEnd, gradDir, itemCtx) {
      const c1 = resolveColor(bg, null, itemCtx);
      const c2 = resolveColor(bgEnd, null, itemCtx);
      if (c1 && c2) {
        const d = String(gradDir || 'diag').toLowerCase();
        const angle = d === 'row' ? '90deg' : d === 'col' ? '180deg' : '135deg';
        el.style.background = `linear-gradient(${angle}, ${c1}, ${c2})`;
      } else if (c1) {
        el.style.background = c1;
      }
    }

    function resolveBoolProp(val, itemCtx) {
      if (val === true) return true;
      if (val && typeof val === 'object' && val.kind) {
        return truthy(evalExpr(val, null, itemCtx || null));
      }
      if (typeof val === 'string' && (val.startsWith('#S') || val.startsWith('#C'))) {
        return !!sigVal(val);
      }
      return false;
    }

    function applyVisualExtras(el, ui, itemCtx) {
      const op = getUiArg(ui, 'opacity', null);
      if (op !== undefined && op !== null) el.style.opacity = String(op);
      const blur = getUiArg(ui, 'blur', null);
      if (blur !== undefined && blur !== null && Number(blur) > 0) {
        el.style.backdropFilter = `blur(${Number(blur)}px)`;
        el.style.webkitBackdropFilter = `blur(${Number(blur)}px)`;
      }
      const anim = getUiArg(ui, 'anim', null);
      if (anim && anim !== 'none') {
        const ms = Number(getUiArg(ui, 'anim_ms', null) ?? 200);
        const kf = anim === 'slide_up' ? 'aionSlideUp' : anim === 'slide_left' ? 'aionSlideLeft' : anim === 'scale' ? 'aionScaleIn' : 'aionFadeIn';
        el.style.animation = `${kf} ${ms}ms cubic-bezier(0.16, 1, 0.3, 1) both`;
      }
      const zIdx = getUiArg(ui, 'z', null);
      if (zIdx !== undefined && zIdx !== null) el.style.zIndex = String(zIdx);
      if (resolveBoolProp(getUiArg(ui, 'skeleton', null), itemCtx)) {
        el.classList.add('aion-skeleton');
      }
    }

    function applyBtnStyle(el, ui, itemCtx) {
      const bg = resolveColor(getUiArg(ui, 'bg', 3), '#2563EB', itemCtx);
      const bgEnd = resolveColor(getUiArg(ui, 'bg_end', null), null, itemCtx);
      const gradDir = getUiArg(ui, 'grad_dir', null);
      applySurfaceBg(el, bg, bgEnd, gradDir, itemCtx);
      applyBorderStyle(el, getUiArg(ui, 'border', null), getUiArg(ui, 'border_w', null), itemCtx);
      applyShadowStyle(el, getUiArg(ui, 'shadow', null));
      const hoverBg = resolveColor(getUiArg(ui, 'hover_bg', null), null, itemCtx);
      if (hoverBg) { el.setAttribute('data-hover-bg', '1'); el.style.setProperty('--aion-hover-bg', hoverBg); }
      const activeBg = resolveColor(getUiArg(ui, 'active_bg', null), null, itemCtx);
      if (activeBg) { el.setAttribute('data-active-bg', '1'); el.style.setProperty('--aion-active-bg', activeBg); }
      const focusRing = resolveColor(getUiArg(ui, 'focus_border', null), null, itemCtx)
        || resolveThemeTokenColor('accent_dark')
        || resolveThemeTokenColor('accent');
      if (focusRing) el.style.setProperty('--aion-focus-ring', focusRing);
      const padX = getUiArg(ui, 'pad_x', null);
      const padY = getUiArg(ui, 'pad_y', null);
      if (padX !== undefined || padY !== undefined) {
        el.style.padding = `${padY ?? 0}px ${padX ?? 0}px`;
        el.style.boxSizing = 'border-box';
      }
      applyVisualExtras(el, ui, itemCtx);
      const isDisabled = resolveBoolProp(getUiArg(ui, 'disabled', null), itemCtx);
      el.disabled = Boolean(isDisabled);
      return isDisabled;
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
      const dynVal = sigVal('#C___theme_' + tokenName);
      if (typeof dynVal === 'string' && dynVal.trim()) return dynVal.trim();
      const themeNode = themeNodeCache || (bundle?.program?.nodes || []).find(n => n.kind?.node_type === 'theme')?.kind;
      if (!themeNode || !Array.isArray(themeNode.tokens)) return null;
      const tok = themeNode.tokens.find(t => t.name === tokenName);
      if (!tok) return null;
      if (themeNode.mode_signal && tok.dark && truthy(sigVal(themeNode.mode_signal))) {
        return tok.dark;
      }
      return tok.light || null;
    }

    function syncThemeCssVars() {
      if (typeof document === 'undefined' || !document.documentElement || !document.documentElement.style) return;
      const rootStyle = document.documentElement.style;
      const accent = resolveThemeTokenColor('accent');
      if (accent) rootStyle.setProperty('--aion-focus-ring', accent);
      const themeNode = themeNodeCache || (bundle?.program?.nodes || []).find(n => n.kind?.node_type === 'theme')?.kind;
      const isDark = Boolean(themeNode && themeNode.mode_signal && truthy(sigVal(themeNode.mode_signal)));
      rootStyle.colorScheme = isDark ? 'dark' : 'light';
      const tipBg = resolveThemeTokenColor('tooltip_bg') || (isDark ? (resolveThemeTokenColor('surface') || '#1E293B') : '#0F172A');
      const tipFg = resolveThemeTokenColor('tooltip_fg') || (isDark ? (resolveThemeTokenColor('text') || '#F8FAFC') : '#F8FAFC');
      const tipBorder = resolveThemeTokenColor('border') || (isDark ? 'rgba(148,163,184,.35)' : 'rgba(148,163,184,.25)');
      rootStyle.setProperty('--aion-tooltip-bg', tipBg);
      rootStyle.setProperty('--aion-tooltip-fg', tipFg);
      rootStyle.setProperty('--aion-tooltip-border', tipBorder);
      rootStyle.setProperty('--aion-dp-bg', resolveThemeTokenColor('surface') || (isDark ? '#1E293B' : '#FFFFFF'));
      rootStyle.setProperty('--aion-dp-fg', resolveThemeTokenColor('text') || (isDark ? '#F8FAFC' : '#0F172A'));
      rootStyle.setProperty('--aion-dp-muted', resolveThemeTokenColor('text_muted') || (isDark ? '#94A3B8' : '#64748B'));
      rootStyle.setProperty('--aion-dp-border', resolveThemeTokenColor('border') || (isDark ? '#334155' : '#E2E8F0'));
      rootStyle.setProperty('--aion-dp-accent', accent || resolveThemeTokenColor('primary') || '#2563EB');
      rootStyle.setProperty('--aion-dp-hover', resolveThemeTokenColor('pill_bg') || resolveThemeTokenColor('surface_alt') || (isDark ? 'rgba(148,163,184,.16)' : '#F1F5F9'));
    }

    let aionTooltipEl = null;
    let aionTooltipTarget = null;
    let aionTooltipInit = false;

    function hideAionTooltip() {
      aionTooltipTarget = null;
      if (!aionTooltipEl) return;
      aionTooltipEl.classList.remove('aion-tooltip-visible', 'aion-tooltip-top', 'aion-tooltip-bottom');
      aionTooltipEl.setAttribute('aria-hidden', 'true');
    }

    function showAionTooltip(targetEl) {
      if (!targetEl || !targetEl.isConnected) { hideAionTooltip(); return; }
      const text = targetEl.getAttribute('data-aion-tooltip');
      if (!text) { hideAionTooltip(); return; }
      ensureTooltipController();
      if (!aionTooltipEl) return;
      aionTooltipTarget = targetEl;
      aionTooltipEl.textContent = text;
      aionTooltipEl.style.left = '0px';
      aionTooltipEl.style.top = '0px';
      aionTooltipEl.classList.remove('aion-tooltip-top', 'aion-tooltip-bottom');
      const tipRect = aionTooltipEl.getBoundingClientRect();
      const tw = tipRect.width || 120;
      const th = tipRect.height || 28;
      const rect = targetEl.getBoundingClientRect();
      const gap = 8;
      const vw = window.innerWidth || 1024;
      const vh = window.innerHeight || 768;
      const spaceAbove = rect.top;
      const spaceBelow = vh - rect.bottom;
      const placeBottom = spaceAbove < th + gap + 8 && spaceBelow >= spaceAbove;
      let top = placeBottom ? (rect.bottom + gap) : (rect.top - th - gap);
      top = Math.max(8, Math.min(vh - th - 8, top));
      let left = rect.left + (rect.width - tw) / 2;
      left = Math.max(8, Math.min(vw - tw - 8, left));
      aionTooltipEl.style.left = Math.round(left) + 'px';
      aionTooltipEl.style.top = Math.round(top) + 'px';
      aionTooltipEl.classList.add(placeBottom ? 'aion-tooltip-bottom' : 'aion-tooltip-top', 'aion-tooltip-visible');
      aionTooltipEl.setAttribute('aria-hidden', 'false');
    }

    function ensureTooltipController() {
      if (aionTooltipInit || typeof document === 'undefined' || !document.body) return;
      aionTooltipInit = true;
      aionTooltipEl = document.createElement('div');
      aionTooltipEl.id = 'aion-tooltip';
      aionTooltipEl.className = 'aion-tooltip';
      aionTooltipEl.setAttribute('role', 'tooltip');
      aionTooltipEl.setAttribute('aria-hidden', 'true');
      document.body.appendChild(aionTooltipEl);
      document.addEventListener('pointerover', (e) => {
        if (e.pointerType === 'touch') return;
        const tgt = e.target && typeof e.target.closest === 'function' ? e.target.closest('[data-aion-tooltip]') : null;
        if (tgt) showAionTooltip(tgt);
      }, true);
      document.addEventListener('pointerout', (e) => {
        if (!aionTooltipTarget) return;
        const rel = e.relatedTarget;
        if (!rel || !aionTooltipTarget.contains(rel)) hideAionTooltip();
      }, true);
      document.addEventListener('focusin', (e) => {
        const tgt = e.target && typeof e.target.closest === 'function' ? e.target.closest('[data-aion-tooltip]') : null;
        if (!tgt) return;
        let isFocusVisible = true;
        try { isFocusVisible = tgt.matches(':focus-visible'); } catch (_) {}
        if (isFocusVisible) showAionTooltip(tgt);
      }, true);
      document.addEventListener('focusout', () => hideAionTooltip(), true);
      document.addEventListener('pointerdown', () => hideAionTooltip(), true);
      document.addEventListener('scroll', () => hideAionTooltip(), true);
      document.addEventListener('keydown', (e) => { if (e.key === 'Escape') hideAionTooltip(); }, true);
    }

    function resolveTooltipText(ui, itemCtx) {
      const raw = getUiNamedRaw(ui, 'tooltip');
      if (!raw) return '';
      if (raw.arg_kind === 'node_ref') {
        const v = sigVal(raw.value);
        return v === undefined || v === null ? '' : String(v);
      }
      if (raw.arg_kind === 'expr') {
        const v = evalExpr(raw.value, null, itemCtx || null);
        return v === undefined || v === null ? '' : String(v);
      }
      if (typeof raw.value === 'string') return resolveText(raw.value, itemCtx || null);
      return '';
    }

    function applyTooltip(el, ui, itemCtx) {
      if (!el || !ui) return el;
      const raw = getUiNamedRaw(ui, 'tooltip');
      if (!raw) return el;
      const text = resolveTooltipText(ui, itemCtx);
      const tgt = (el.tagName === 'DIV' && el.children && el.children[0] && /^(INPUT|TEXTAREA)$/.test(el.children[0].tagName)) ? el.children[0] : el;
      if (!text) {
        tgt.removeAttribute('data-aion-tooltip');
        tgt.removeAttribute('title');
        if (aionTooltipTarget === tgt) hideAionTooltip();
        return el;
      }
      tgt.setAttribute('data-aion-tooltip', text);
      tgt.setAttribute('title', text);
      if (!tgt.hasAttribute('aria-label')) tgt.setAttribute('aria-label', text);
      if (!itemCtx) {
        if (typeof raw.value === 'string' && raw.arg_kind === 'str' && raw.value.includes('{')) {
          tgt.setAttribute('data-aion-tooltip-tpl', raw.value);
        } else if (typeof raw.value === 'string' && raw.arg_kind === 'node_ref') {
          tgt.setAttribute('data-aion-tooltip-sig', raw.value);
        }
      }
      el.style.pointerEvents = 'auto';
      if (tgt !== el) tgt.style.pointerEvents = 'auto';
      ensureTooltipController();
      if (aionTooltipTarget === tgt) showAionTooltip(tgt);
      return el;
    }

    function resolveColor(val, fallback, itemCtx) {
      if (val && typeof val === 'object' && val.kind) {
        const resolved = evalExpr(val, null, itemCtx || null);
        return (typeof resolved === 'string' && resolved.trim()) ? resolved.trim() : fallback;
      }
      if (typeof val === 'string' && (val.startsWith('#S') || val.startsWith('#C'))) {
        const resolved = sigVal(val);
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
      const align = getUiArg(ui, 'align', null);
      if (align) {
        el.style.textAlign = String(align);
        el.style.justifyContent = align === 'center' ? 'center' : align === 'right' ? 'flex-end' : 'flex-start';
      }
      const ls = getUiArg(ui, 'letter_spacing', null);
      if (ls !== undefined && ls !== null) el.style.letterSpacing = Number(ls) + 'px';
      const lh = getUiArg(ui, 'line_height', null);
      if (lh !== undefined && lh !== null) el.style.lineHeight = String(lh);
      if (hasUiFlag(ui, 'italic')) el.style.fontStyle = 'italic';
      const decs = [];
      if (hasUiFlag(ui, 'underline')) decs.push('underline');
      if (hasUiFlag(ui, 'strike')) decs.push('line-through');
      if (decs.length) el.style.textDecoration = decs.join(' ');
      const op = getUiArg(ui, 'opacity', null);
      if (op !== undefined && op !== null) el.style.opacity = String(op);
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
        if (getDynamicListSig(nodeMap[p])) return true;
        cur = p;
      }
      return false;
    }

    const AION_I18N_DEFAULTS = { search_placeholder: 'Search...', no_results: 'No results', searching: 'Searching...', error_prefix: 'Error: ' };
    let AION_I18N = Object.assign({}, AION_I18N_DEFAULTS);
    function aionT(key) { return AION_I18N[key] ?? AION_I18N_DEFAULTS[key] ?? key; }
    let AION_ROUTING = 'hash';
    function aionApplyBundleConfig(b) {
      AION_I18N = Object.assign({}, AION_I18N_DEFAULTS, (b && b.i18n) || {});
      AION_ROUTING = (b && b.routing === 'history') ? 'history' : 'hash';
      try { if (b && b.lang) document.documentElement.lang = b.lang; } catch (_) {}
    }
function aionReportError(err, ctx) {
      const node_id = (ctx && ctx.node_id) || null;
      const src = node_id && bundle && bundle.sourceMap ? bundle.sourceMap[node_id] : undefined;
      const diag = {
        code: 'E_RUNTIME_EVENT',
        node_id,
        event: (ctx && ctx.event) || null,
        action: (ctx && ctx.action) || null,
        message: String((err && err.message) || err),
        source: src === undefined ? null : src
      };
      try { window.__aionLastError = diag; } catch (_) {}
      try { console.error('[AION]', JSON.stringify(diag)); } catch (_) {}
      try { if (typeof window.onaionerror === 'function') window.onaionerror(diag); } catch (_) {}
      return diag;
    }
    if (typeof window !== 'undefined' && window.addEventListener && !window.__aionErrHooked) {
      window.__aionErrHooked = true;
      window.addEventListener('error', (ev) => { if (!window.__aionLastError || window.__aionLastError.message !== String(ev.message)) aionReportError(ev.error || ev.message, { node_id: null, event: null, action: null }); });
      window.addEventListener('unhandledrejection', (ev) => aionReportError(ev.reason, { node_id: null, event: null, action: null }));
    }
    function aionScreenSlug(id) {
      return String(id || '').replace(/^#N_?/, '');
    }
    function aionApplyHashQueryParams() {
      try {
        const hash = AION_ROUTING === 'history' ? String(window.location.search || '') : String(window.location.hash || '');
        const qIdx = hash.indexOf('?');
        if (qIdx < 0) return;
        const qs = new URLSearchParams(hash.slice(qIdx + 1));
        for (const [k, v] of qs.entries()) {
          const sigId = k.startsWith('#') ? k : ('#S_' + k);
          if (!(sigId in signalTypes)) continue;
          const coerced = coerceVal(sigId, v);
          setSignalSafe(sigId, coerced);
        }
      } catch (_) {}
    }
    function aionResolveScreenFromHash(children) {
      try {
        const rawSrc = AION_ROUTING === 'history' ? String(window.location.pathname || '') : String(window.location.hash || '');
        const raw = decodeURIComponent(rawSrc.replace(/^#?\/?/, '')).split('?')[0].trim();
        if (!raw) return null;
        const firstSeg = raw.split('/')[0];
        for (const cid of children) {
          if (cid === raw || cid === ('#' + raw) || aionScreenSlug(cid) === raw || aionScreenSlug(cid) === firstSeg) {
            aionApplyHashQueryParams();
            return cid;
          }
        }
      } catch (_) {}
      return null;
    }
    function aionUpdateDocTitle(screenId) {
      if (typeof document === 'undefined') return;
      const screenUi = screenId ? (programNodeMap[screenId] || bundle?.program?.nodes?.find(x => x.id === screenId)?.kind) : null;
      const rawTitle = screenUi ? getUiArg(screenUi, 'title', null) : null;
      const resolved = (rawTitle !== null && rawTitle !== undefined && rawTitle !== '')
        ? resolveText(String(rawTitle), null).trim()
        : '';
      if (resolved) {
        document.title = (bundle?.appName ? bundle.appName + ' · ' : '') + resolved;
      } else if (bundle?.appName) {
        document.title = bundle.appName;
      }
    }
    let __aionHistoryBound = false;
    function initRouters() {
      let initialTitleScreen = null;
      for (const n of bundle.program.nodes) {
        const ui = n.kind;
        if (ui?.node_type === 'ui' && ui.widget === 'ROUTER') {
          const children = ui.body?.body_kind === 'children' ? ui.body.value : [];
          const fromHash = aionResolveScreenFromHash(children);
          const initial = fromHash || getUiArg(ui, 'initial', 0) || children[0];
          if (initial && !(n.id in activeScreens)) activeScreens[n.id] = initial;
          if (!initialTitleScreen && activeScreens[n.id]) initialTitleScreen = activeScreens[n.id];
        }
      }
      if (initialTitleScreen) {
        try { aionUpdateDocTitle(initialTitleScreen); } catch (_) {}
      }
      if (!__aionHistoryBound && typeof window !== 'undefined' && window.addEventListener) {
        __aionHistoryBound = true;
        const syncFromUrl = () => {
          for (const n of bundle.program.nodes) {
            const ui = n.kind;
            if (ui?.node_type === 'ui' && ui.widget === 'ROUTER') {
              const children = ui.body?.body_kind === 'children' ? ui.body.value : [];
              const target = aionResolveScreenFromHash(children) || getUiArg(ui, 'initial', 0) || children[0];
              if (target && activeScreens[n.id] !== target) {
                navigateTo(target, { skipPush: true });
                return;
              }
            }
          }
        };
        window.addEventListener('popstate', syncFromUrl);
        window.addEventListener('hashchange', syncFromUrl);
      }
    }

    function evalUiVisibleArg(rawNamed, sigs, itemCtx) {
      if (!rawNamed) return true;
      if (rawNamed.arg_kind === 'expr') {
        const curSigs = sigs || (typeof currentSignals === 'function' ? currentSignals() : signals);
        return truthy(evalExpr.length >= 4 ? evalExpr(rawNamed.value, null, curSigs, itemCtx) : evalExpr(rawNamed.value, null, itemCtx));
      }
      const v = rawNamed.value;
      if (rawNamed.arg_kind === 'node_ref' || (typeof v === 'string' && (v.startsWith('#S') || v.startsWith('#C')))) {
        return truthy(sigs && (v in sigs) ? sigs[v] : sigVal(v));
      }
      return truthy(v);
    }

    function evalUiVisible(ui, sigs, itemCtx) {
      if (!ui) return true;
      const baseArg = getUiNamedRaw(ui, 'visible');
      if (!evalUiVisibleArg(baseArg, sigs, itemCtx)) return false;
      const vw = Math.max(320, window.innerWidth || 1280);
      const rKey = vw > 1100 ? 'visible_desktop' : (vw >= 600 ? 'visible_tablet' : 'visible_mobile');
      const rArg = getUiNamedRaw(ui, rKey);
      return evalUiVisibleArg(rArg, sigs, itemCtx);
    }

    function isNodeVisible(id, nodeMap, parentMap) {
      if (isInsideDynamicListTemplate(id, nodeMap, parentMap)) return false;
      const curSigs = typeof currentSignals === 'function' ? currentSignals() : signals;
      let mc = id;
      while (mc) {
        const mu = nodeMap[mc];
        if (mu?.widget === 'MODAL' && !truthy(sigVal(getUiArg(mu, 'open', 0)))) return false;
        if (!evalUiVisible(mu, curSigs, null)) return false;
        mc = parentMap[mc];
      }
      let cur = id;
      while (cur) {
        const p = parentMap[cur];
        if (!p) break;
        const pUi = nodeMap[p];
        if (pUi?.widget === 'ROUTER' && activeScreens[p] && activeScreens[p] !== cur) return false;
        cur = p;
      }
      return true;
    }

    function navigateTo(targetId, navOpts) {
      for (const n of bundle.program.nodes) {
        const ui = n.kind;
        if (ui?.node_type === 'ui' && ui.widget === 'ROUTER') {
          const children = ui.body?.body_kind === 'children' ? ui.body.value : [];
          if (children.includes(targetId)) {
            activeScreens[n.id] = targetId;
            if (typeof aionSyncActiveComputed === 'function') aionSyncActiveComputed();
            if (!navOpts?.skipPush && typeof window !== 'undefined' && window.history && window.history.pushState) {
              try {
                if (AION_ROUTING === 'history') {
                  const nextPath = '/' + aionScreenSlug(targetId);
                  if (window.location.pathname !== nextPath) {
                    window.history.pushState({ aionScreen: targetId }, '', nextPath + (window.location.search || ''));
                  }
                } else {
                  const nextHash = '#/' + aionScreenSlug(targetId);
                  if (window.location.hash !== nextHash) {
                    window.history.pushState({ aionScreen: targetId }, '', nextHash);
                  }
                }
              } catch (_) {}
            }
            try { aionUpdateDocTitle(targetId); } catch (_) {}
            renderStage();
            const screenUi = bundle.program.nodes.find(x => x.id === targetId)?.kind;
            if (screenUi) runNodeEvent(screenUi, 'init', null);
            return true;
          }
        }
      }
      return false;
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
    function aionDaysInMonth(y, m) {
      return new Date(Date.UTC(y, m, 0)).getUTCDate();
    }
    function aionIsEmptyOrSentinelDate(raw) {
      const s = String(raw ?? '').trim();
      return !s || s === '01/01/1970' || s === '1/1/1970';
    }
    function aionParseDateParts(raw, fmt) {
      const val = String(raw ?? '').trim();
      if (!val) return null;
      const f = (fmt !== undefined && fmt !== null) ? String(fmt).trim() : '';
      if (f) {
        let vi = 0, fi = 0;
        let y = null, m = null, d = null, h = 0, min = 0, sec = 0;
        const readDigits = (minL, maxL) => {
          const start = vi;
          while (vi < val.length && (vi - start) < maxL && val.charCodeAt(vi) >= 48 && val.charCodeAt(vi) <= 57) vi++;
          if (vi - start < minL) return null;
          return Number(val.slice(start, vi));
        };
        while (fi < f.length) {
          const rest = f.slice(fi);
          if (rest.startsWith('YYYY')) { y = readDigits(4, 4); if (y === null) return null; fi += 4; }
          else if (rest.startsWith('MM')) { m = readDigits(2, 2); if (m === null) return null; fi += 2; }
          else if (rest.startsWith('M')) { m = readDigits(1, 2); if (m === null) return null; fi += 1; }
          else if (rest.startsWith('DD') || rest.startsWith('dd')) { d = readDigits(2, 2); if (d === null) return null; fi += 2; }
          else if (rest.startsWith('D') || rest.startsWith('d')) { d = readDigits(1, 2); if (d === null) return null; fi += 1; }
          else if (rest.startsWith('HH')) { h = readDigits(2, 2); if (h === null) return null; fi += 2; }
          else if (rest.startsWith('H')) { h = readDigits(1, 2); if (h === null) return null; fi += 1; }
          else if (rest.startsWith('mm')) { min = readDigits(2, 2); if (min === null) return null; fi += 2; }
          else if (rest.startsWith('ss')) { sec = readDigits(2, 2); if (sec === null) return null; fi += 2; }
          else {
            if (vi >= val.length || val[vi] !== f[fi]) return null;
            vi++; fi++;
          }
        }
        if (vi !== val.length || y === null || m === null || d === null) return null;
        if (m < 1 || m > 12 || d < 1 || d > aionDaysInMonth(y, m) || h < 0 || h > 23 || min < 0 || min > 59 || sec < 0 || sec > 59) return null;
        return { y, m, d, h, min, sec };
      }
      if (/^-?\d+$/.test(val)) {
        const dt = new Date(Number(val));
        if (isNaN(dt.getTime())) return null;
        return { y: dt.getUTCFullYear(), m: dt.getUTCMonth() + 1, d: dt.getUTCDate(), h: dt.getUTCHours(), min: dt.getUTCMinutes(), sec: dt.getUTCSeconds() };
      }
      const iso = /^(\d{4})-(\d{2})-(\d{2})(?:[T ](\d{2}):(\d{2})(?::(\d{2}))?)?/.exec(val);
      if (iso) {
        const y = Number(iso[1]), m = Number(iso[2]), d = Number(iso[3]);
        const h = Number(iso[4] || 0), min = Number(iso[5] || 0), sec = Number(iso[6] || 0);
        if (m < 1 || m > 12 || d < 1 || d > aionDaysInMonth(y, m)) return null;
        return { y, m, d, h, min, sec };
      }
      return null;
    }
    function aionParseDate(raw, fmt) {
      const p = aionParseDateParts(raw, fmt);
      if (!p) return 0;
      return Date.UTC(p.y, p.m - 1, p.d, p.h || 0, p.min || 0, p.sec || 0);
    }
    function aionFormatDateParts(y, m, d, fmt) {
      const f = (fmt && String(fmt).trim()) ? String(fmt).trim() : 'YYYY-MM-DD';
      const p2 = n => String(n).padStart(2, '0');
      return f.replace(/YYYY|MM|M|DD|dd|D|d/g, tok => {
        if (tok === 'YYYY') return String(y).padStart(4, '0');
        if (tok === 'MM') return p2(m);
        if (tok === 'M') return String(m);
        if (tok === 'DD' || tok === 'dd') return p2(d);
        return String(d);
      });
    }
    function aionParseDateFlexible(raw, fmt) {
      if (aionIsEmptyOrSentinelDate(raw)) return null;
      return (fmt ? aionParseDateParts(raw, fmt) : null) || aionParseDateParts(raw, 'YYYY-MM-DD') || aionParseDateParts(raw, null);
    }
    function aionDateKey(p) {
      return p ? (p.y * 10000 + p.m * 100 + p.d) : null;
    }
    function aionResolveStrProp(raw) {
      if (raw === undefined || raw === null) return '';
      if (typeof raw === 'string' && (raw.startsWith('#S') || raw.startsWith('#C'))) {
        return String(sigVal(raw) ?? '');
      }
      if (typeof raw === 'object' && raw.kind) return String(evalExpr(raw, null, null) ?? '');
      return String(raw);
    }
    function aionOpenDatePicker(opts) {
      const {
        valueParts, minParts, maxParts, locale, firstDay, clearable, placeholder, accentColor, onSelect, onClose
      } = opts;
      const loc = locale || (typeof navigator !== 'undefined' && navigator.language) || 'es-MX';
      const isEs = loc.toLowerCase().startsWith('es');
      const startWeekDay = (firstDay === 0 || firstDay === 1) ? firstDay : (isEs ? 1 : 0);
      const todayDt = new Date();
      const today = { y: todayDt.getFullYear(), m: todayDt.getMonth() + 1, d: todayDt.getDate() };
      const minKey = aionDateKey(minParts);
      const maxKey = aionDateKey(maxParts);
      const isInBounds = (y, m, d) => {
        const k = y * 10000 + m * 100 + d;
        if (minKey !== null && k < minKey) return false;
        if (maxKey !== null && k > maxKey) return false;
        return true;
      };

      let selected = valueParts ? { y: valueParts.y, m: valueParts.m, d: valueParts.d } : null;
      let viewY = selected ? selected.y : today.y;
      let viewM = selected ? selected.m : today.m;
      let mode = 'days'; // 'days' | 'years'

      const backdrop = document.createElement('div');
      backdrop.className = 'aion-dp-backdrop';
      const dialog = document.createElement('div');
      dialog.className = 'aion-dp-dialog';
      dialog.setAttribute('role', 'dialog');
      dialog.setAttribute('aria-modal', 'true');
      if (accentColor) dialog.style.setProperty('--aion-dp-accent', accentColor);
      backdrop.appendChild(dialog);

      const header = document.createElement('div');
      header.className = 'aion-dp-header';
      const eyebrow = document.createElement('div');
      eyebrow.className = 'aion-dp-eyebrow';
      eyebrow.textContent = placeholder || (isEs ? 'Seleccionar fecha' : 'Select date');
      const selTitle = document.createElement('div');
      selTitle.className = 'aion-dp-selected';
      header.appendChild(eyebrow);
      header.appendChild(selTitle);
      dialog.appendChild(header);

      const nav = document.createElement('div');
      nav.className = 'aion-dp-nav';
      const monthBtn = document.createElement('button');
      monthBtn.type = 'button';
      monthBtn.className = 'aion-dp-month-btn';
      const navArrows = document.createElement('div');
      navArrows.className = 'aion-dp-nav-arrows';
      const prevBtn = document.createElement('button');
      prevBtn.type = 'button';
      prevBtn.className = 'aion-dp-icon-btn';
      prevBtn.setAttribute('aria-label', isEs ? 'Mes anterior' : 'Previous month');
      prevBtn.textContent = '\u2039';
      const nextBtn = document.createElement('button');
      nextBtn.type = 'button';
      nextBtn.className = 'aion-dp-icon-btn';
      nextBtn.setAttribute('aria-label', isEs ? 'Mes siguiente' : 'Next month');
      nextBtn.textContent = '\u203A';
      navArrows.appendChild(prevBtn);
      navArrows.appendChild(nextBtn);
      nav.appendChild(monthBtn);
      nav.appendChild(navArrows);
      dialog.appendChild(nav);

      const bodyWrap = document.createElement('div');
      dialog.appendChild(bodyWrap);

      const footer = document.createElement('div');
      footer.className = 'aion-dp-footer';
      const leftGrp = document.createElement('div');
      leftGrp.className = 'aion-dp-footer-grp';
      const rightGrp = document.createElement('div');
      rightGrp.className = 'aion-dp-footer-grp';
      const todayBtn = document.createElement('button');
      todayBtn.type = 'button';
      todayBtn.className = 'aion-dp-btn';
      todayBtn.textContent = isEs ? 'Hoy' : 'Today';
      todayBtn.disabled = !isInBounds(today.y, today.m, today.d);
      leftGrp.appendChild(todayBtn);
      if (clearable) {
        const clrBtn = document.createElement('button');
        clrBtn.type = 'button';
        clrBtn.className = 'aion-dp-btn is-muted';
        clrBtn.textContent = isEs ? 'Limpiar' : 'Clear';
        clrBtn.onclick = () => { close(); onSelect(null); };
        leftGrp.appendChild(clrBtn);
      }
      const cancelBtn = document.createElement('button');
      cancelBtn.type = 'button';
      cancelBtn.className = 'aion-dp-btn is-muted';
      cancelBtn.textContent = isEs ? 'Cancelar' : 'Cancel';
      const okBtn = document.createElement('button');
      okBtn.type = 'button';
      okBtn.className = 'aion-dp-btn is-primary';
      okBtn.textContent = isEs ? 'Aceptar' : 'OK';
      rightGrp.appendChild(cancelBtn);
      rightGrp.appendChild(okBtn);
      footer.appendChild(leftGrp);
      footer.appendChild(rightGrp);
      dialog.appendChild(footer);

      const fmtHeader = (p) => {
        if (!p) return isEs ? 'Sin fecha' : 'No date';
        try {
          return new Intl.DateTimeFormat(loc, { weekday: 'short', day: 'numeric', month: 'short', year: 'numeric', timeZone: 'UTC' })
            .format(new Date(Date.UTC(p.y, p.m - 1, p.d)));
        } catch (_) {
          return aionFormatDateParts(p.y, p.m, p.d, 'DD/MM/YYYY');
        }
      };
      const fmtMonthYear = (y, m) => {
        try {
          return new Intl.DateTimeFormat(loc, { month: 'long', year: 'numeric', timeZone: 'UTC' })
            .format(new Date(Date.UTC(y, m - 1, 1)));
        } catch (_) {
          return `${String(m).padStart(2, '0')}/${y}`;
        }
      };
      const getWeekdayNames = () => {
        const names = [];
        for (let i = 0; i < 7; i++) {
          const dow = (startWeekDay + i) % 7; // 2023-01-01 was Sunday (0)
          try {
            names.push(new Intl.DateTimeFormat(loc, { weekday: 'narrow', timeZone: 'UTC' }).format(new Date(Date.UTC(2023, 0, 1 + dow))));
          } catch (_) {
            names.push(['D', 'L', 'M', 'X', 'J', 'V', 'S'][dow]);
          }
        }
        return names;
      };

      const close = () => {
        document.removeEventListener('keydown', onKeyDown, true);
        if (backdrop.parentNode) backdrop.parentNode.removeChild(backdrop);
        if (typeof onClose === 'function') onClose();
      };

      const moveSelectionByDays = (delta) => {
        const base = selected || { y: viewY, m: viewM, d: 1 };
        const dt = new Date(Date.UTC(base.y, base.m - 1, base.d + delta));
        const ny = dt.getUTCFullYear(), nm = dt.getUTCMonth() + 1, nd = dt.getUTCDate();
        viewY = ny; viewM = nm;
        if (isInBounds(ny, nm, nd)) selected = { y: ny, m: nm, d: nd };
        renderBody();
      };

      const onKeyDown = (e) => {
        if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); close(); return; }
        if (mode === 'days') {
          if (e.key === 'ArrowLeft') { e.preventDefault(); moveSelectionByDays(-1); }
          else if (e.key === 'ArrowRight') { e.preventDefault(); moveSelectionByDays(1); }
          else if (e.key === 'ArrowUp') { e.preventDefault(); moveSelectionByDays(-7); }
          else if (e.key === 'ArrowDown') { e.preventDefault(); moveSelectionByDays(7); }
          else if (e.key === 'PageUp') { e.preventDefault(); stepMonth(-1); }
          else if (e.key === 'PageDown') { e.preventDefault(); stepMonth(1); }
          else if (e.key === 'Enter' && selected) { e.preventDefault(); close(); onSelect(selected); }
        }
      };

      const stepMonth = (delta) => {
        viewM += delta;
        if (viewM < 1) { viewM = 12; viewY--; }
        if (viewM > 12) { viewM = 1; viewY++; }
        renderBody();
      };

      const renderBody = () => {
        selTitle.textContent = fmtHeader(selected);
        monthBtn.textContent = fmtMonthYear(viewY, viewM) + (mode === 'days' ? ' \u25BE' : ' \u25B4');
        navArrows.style.visibility = mode === 'days' ? 'visible' : 'hidden';
        okBtn.disabled = !selected;
        bodyWrap.innerHTML = '';

        if (mode === 'years') {
          const yearsEl = document.createElement('div');
          yearsEl.className = 'aion-dp-years';
          const minY = minParts ? Math.min(minParts.y, viewY - 20) : 1920;
          const maxY = maxParts ? Math.max(maxParts.y, viewY + 20) : 2100;
          let activeBtn = null;
          for (let y = minY; y <= maxY; y++) {
            const yb = document.createElement('button');
            yb.type = 'button';
            yb.className = 'aion-dp-year' + (y === viewY ? ' is-selected' : '');
            yb.textContent = String(y);
            yb.onclick = () => { viewY = y; mode = 'days'; renderBody(); };
            yearsEl.appendChild(yb);
            if (y === viewY) activeBtn = yb;
          }
          bodyWrap.appendChild(yearsEl);
          if (activeBtn) setTimeout(() => { try { activeBtn.scrollIntoView({ block: 'center' }); } catch (_) {} }, 0);
          return;
        }

        const wdRow = document.createElement('div');
        wdRow.className = 'aion-dp-weekdays';
        for (const wn of getWeekdayNames()) {
          const sp = document.createElement('span');
          sp.textContent = wn;
          wdRow.appendChild(sp);
        }
        bodyWrap.appendChild(wdRow);

        const grid = document.createElement('div');
        grid.className = 'aion-dp-grid';
        const firstDow = new Date(Date.UTC(viewY, viewM - 1, 1)).getUTCDay();
        const leading = (firstDow - startWeekDay + 7) % 7;
        for (let i = 0; i < leading; i++) {
          const pad = document.createElement('span');
          grid.appendChild(pad);
        }
        const totalDays = aionDaysInMonth(viewY, viewM);
        for (let d = 1; d <= totalDays; d++) {
          const btn = document.createElement('button');
          btn.type = 'button';
          btn.className = 'aion-dp-day';
          btn.textContent = String(d);
          const allowed = isInBounds(viewY, viewM, d);
          btn.disabled = !allowed;
          if (today.y === viewY && today.m === viewM && today.d === d) btn.classList.add('is-today');
          if (selected && selected.y === viewY && selected.m === viewM && selected.d === d) btn.classList.add('is-selected');
          btn.onclick = () => {
            if (!allowed) return;
            selected = { y: viewY, m: viewM, d };
            renderBody();
          };
          btn.ondblclick = () => {
            if (!allowed) return;
            selected = { y: viewY, m: viewM, d };
            close();
            onSelect(selected);
          };
          grid.appendChild(btn);
        }
        bodyWrap.appendChild(grid);
      };

      monthBtn.onclick = () => { mode = mode === 'days' ? 'years' : 'days'; renderBody(); };
      prevBtn.onclick = () => stepMonth(-1);
      nextBtn.onclick = () => stepMonth(1);
      todayBtn.onclick = () => {
        if (!isInBounds(today.y, today.m, today.d)) return;
        selected = { y: today.y, m: today.m, d: today.d };
        viewY = today.y; viewM = today.m; mode = 'days';
        renderBody();
      };
      cancelBtn.onclick = () => close();
      okBtn.onclick = () => { if (selected) { close(); onSelect(selected); } };
      backdrop.onclick = (e) => { if (e.target === backdrop) close(); };
      document.addEventListener('keydown', onKeyDown, true);

      renderBody();
      const mountRoot = document.getElementById('stage') || document.body;
      mountRoot.appendChild(backdrop);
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
    function aionToUint8Array(raw) {
      if (raw instanceof Uint8Array) return raw;
      if (raw instanceof ArrayBuffer) return new Uint8Array(raw);
      if (ArrayBuffer.isView(raw)) return new Uint8Array(raw.buffer, raw.byteOffset, raw.byteLength);
      if (Array.isArray(raw)) return new Uint8Array(raw);
      if (raw && typeof raw === 'object' && raw.bytes !== undefined) return aionToUint8Array(raw.bytes);
      if (typeof raw === 'string') {
        if (raw.startsWith('data:')) {
          const idx = raw.indexOf(',');
          const b64 = idx >= 0 ? raw.slice(idx + 1) : '';
          return aionBase64Decode(b64);
        }
        return new TextEncoder().encode(raw);
      }
      return new Uint8Array(0);
    }
    function aionBase64Encode(raw) {
      try {
        let u8;
        if (raw instanceof Uint8Array) {
          u8 = raw;
        } else if (raw instanceof ArrayBuffer) {
          u8 = new Uint8Array(raw);
        } else if (ArrayBuffer.isView(raw)) {
          u8 = new Uint8Array(raw.buffer, raw.byteOffset, raw.byteLength);
        } else if (Array.isArray(raw)) {
          u8 = new Uint8Array(raw);
        } else if (raw && typeof raw === 'object' && raw.bytes !== undefined) {
          return aionBase64Encode(raw.bytes);
        } else if (typeof raw === 'string') {
          u8 = new TextEncoder().encode(raw);
        } else if (raw == null) {
          u8 = new Uint8Array(0);
        } else {
          u8 = new TextEncoder().encode(String(raw));
        }
        const chunkSize = 8192;
        const parts = [];
        for (let i = 0; i < u8.length; i += chunkSize) {
          parts.push(String.fromCharCode.apply(null, u8.subarray(i, Math.min(i + chunkSize, u8.length))));
        }
        return btoa(parts.join(''));
      } catch {
        return '';
      }
    }
    function aionBase64Decode(raw) {
      try {
        let s = String(raw ?? '').replace(/\s+/g, '');
        if (!s) return new Uint8Array(0);
        const rem = s.length % 4;
        if (rem === 1) return new Uint8Array(0);
        if (rem > 0) s += '='.repeat(4 - rem);
        const bin = atob(s);
        const u8 = new Uint8Array(bin.length);
        for (let i = 0; i < bin.length; i++) u8[i] = bin.charCodeAt(i);
        return u8;
      } catch {
        return new Uint8Array(0);
      }
    }
    function aionDownloadBlob(data, filename, mime) {
      try {
        const u8 = aionToUint8Array(data);
        const fname = String(filename || (data && typeof data === 'object' && data.name) || 'download');
        const mimeType = String(mime || (data && typeof data === 'object' && data.mime) || 'application/octet-stream');
        if (window.ipc && typeof window.ipc.postMessage === 'function') {
          let bin = '';
          const step = 0x8000;
          for (let i = 0; i < u8.length; i += step) {
            bin += String.fromCharCode.apply(null, u8.subarray(i, i + step));
          }
          window.ipc.postMessage(JSON.stringify({ aion_download: true, name: fname, mime: mimeType, data_b64: btoa(bin) }));
          return;
        }
        const blob = new Blob([u8], { type: mimeType });
        const url = URL.createObjectURL(blob);
        const a = document.createElement('a');
        a.href = url;
        a.download = fname;
        a.style.display = 'none';
        document.body.appendChild(a);
        a.click();
        setTimeout(() => { try { URL.revokeObjectURL(url); a.remove(); } catch (_) {} }, 1500);
      } catch (e) {
        console.warn('AION DOWNLOAD failed:', e);
      }
    }
    function aionBuildMultipartBody(obj) {
      const fd = new FormData();
      const appendOne = (k, v) => {
        if (v === undefined || v === null) return;
        if (v instanceof Blob) {
          fd.append(k, v, v.name || k);
        } else if (v instanceof Uint8Array) {
          fd.append(k, new Blob([v], { type: 'application/octet-stream' }), k);
        } else if (typeof v === 'object' && ('bytes' in v)) {
          const u8 = aionToUint8Array(v.bytes);
          const blob = new Blob([u8], { type: v.mime || 'application/octet-stream' });
          fd.append(k, blob, v.name || k);
        } else {
          fd.append(k, String(v));
        }
      };
      for (const [k, v] of Object.entries(obj || {})) {
        if (Array.isArray(v) && v.length > 0 && v.every(x => x instanceof Blob || (x && typeof x === 'object' && 'bytes' in x))) {
          for (const item of v) appendOne(k, item);
        } else {
          appendOne(k, v);
        }
      }
      return fd;
    }
    function aionIsBinaryResponse(ct, apiNode) {
      const respProp = String((apiNode.props || []).find(p => p.key === 'response')?.value || '').toLowerCase();
      if (respProp === 'blob' || respProp === 'bytes') return true;
      if (apiNode.output && apiNode.output.out_kind === 'type' && String(apiNode.output.value || '').toLowerCase() === 'bytes') return true;
      const mime = (ct || '').split(';')[0].trim().toLowerCase();
      return mime === 'application/pdf' || mime === 'application/xml' || mime === 'text/xml'
        || mime === 'application/zip' || mime === 'text/csv' || mime === 'application/octet-stream'
        || mime.startsWith('image/');
    }
    function aionFilenameFromDisposition(cd) {
      if (!cd) return '';
      const m = /filename\*?=(?:UTF-8''|")?([^";\r\n]+)/i.exec(cd);
      return m ? decodeURIComponent(m[1].replace(/"/g, '').trim()) : '';
    }
    function aionPickFiles(accept, multiple) {
      return new Promise((resolve) => {
        const inp = document.createElement('input');
        inp.type = 'file';
        if (accept) inp.accept = String(accept);
        if (multiple) inp.multiple = true;
        inp.style.display = 'none';
        let settled = false;
        const finish = (val) => {
          if (settled) return;
          settled = true;
          try { inp.remove(); } catch (_) {}
          resolve(val);
        };
        inp.onchange = async () => {
          const files = Array.from(inp.files || []);
          const out = [];
          for (const f of files) {
            const ab = await f.arrayBuffer();
            out.push({
              name: f.name,
              mime: f.type || 'application/octet-stream',
              bytes: Array.from(new Uint8Array(ab)),
              size: f.size
            });
          }
          finish(multiple ? out : (out[0] || null));
        };
        inp.oncancel = () => finish(multiple ? [] : null);
        document.body.appendChild(inp);
        inp.click();
      });
    }
    function aionCanvasToPng(nodeId) {
      try {
        const cvs = document.querySelector('canvas[data-aion-id="' + String(nodeId || '') + '"]');
        if (!cvs) return [];
        const dataUrl = cvs.toDataURL('image/png');
        return Array.from(aionToUint8Array(dataUrl));
      } catch (_) {
        return [];
      }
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

    function normalizeKeyComboJs(raw) {
      let ctrl = false, alt = false, shift = false, meta = false, key = '';
      for (const part of String(raw || '').split('+')) {
        const p = part.trim();
        if (!p) continue;
        const l = p.toLowerCase();
        if (l === 'ctrl' || l === 'control' || l === 'cmd' || l === 'command' || l === 'mod') ctrl = true;
        else if (l === 'alt' || l === 'option' || l === 'opt') alt = true;
        else if (l === 'shift') shift = true;
        else if (l === 'meta' || l === 'super' || l === 'win') meta = true;
        else if (l === 'esc' || l === 'escape') key = 'Escape';
        else if (l === 'enter' || l === 'return') key = 'Enter';
        else if (l === 'tab') key = 'Tab';
        else if (l === 'space' || l === 'spacebar' || p === ' ') key = 'Space';
        else if (l === 'backspace') key = 'Backspace';
        else if (l === 'del' || l === 'delete') key = 'Delete';
        else if (l === 'up' || l === 'arrowup') key = 'ArrowUp';
        else if (l === 'down' || l === 'arrowdown') key = 'ArrowDown';
        else if (l === 'left' || l === 'arrowleft') key = 'ArrowLeft';
        else if (l === 'right' || l === 'arrowright') key = 'ArrowRight';
        else if (l === 'home') key = 'Home';
        else if (l === 'end') key = 'End';
        else if (l === 'pageup') key = 'PageUp';
        else if (l === 'pagedown') key = 'PageDown';
        else if (p.length === 1) key = p.toUpperCase();
        else if (/^f([1-9]|1[0-2])$/i.test(p)) key = p.toUpperCase();
        else key = p;
      }
      if (!key) return '';
      const out = [];
      if (ctrl) out.push('Ctrl');
      if (alt) out.push('Alt');
      if (shift) out.push('Shift');
      if (meta) out.push('Meta');
      out.push(key);
      return out.join('+');
    }

    function eventToKeyCombo(e) {
      const k = e.key;
      if (!k || k === 'Control' || k === 'Shift' || k === 'Alt' || k === 'Meta') return '';
      const isMac = /Mac|iPhone|iPad/i.test(navigator.platform || navigator.userAgent || '');
      const parts = [];
      if (e.ctrlKey || (isMac && e.metaKey)) parts.push('Ctrl');
      if (e.altKey) parts.push('Alt');
      if (e.shiftKey) parts.push('Shift');
      if (!isMac && e.metaKey) parts.push('Meta');
      parts.push(k === ' ' ? 'Space' : k);
      return normalizeKeyComboJs(parts.join('+'));
    }

    function startKeyShortcuts() {
      if (window.__aionKeyHandler) window.removeEventListener('keydown', window.__aionKeyHandler);
      window.__aionKeyHandler = async (e) => {
        const combo = eventToKeyCombo(e);
        if (!combo) return;
        const inInput = ['INPUT', 'TEXTAREA', 'SELECT'].includes(document.activeElement?.tagName);
        const hasMod = e.ctrlKey || e.metaKey || e.altKey;
        if (inInput && !hasMod && combo !== 'Escape') return;
        const inactiveScreens = new Set();
        for (const n of bundle.program.nodes) {
          if (n.kind?.node_type === 'ui' && n.kind.widget === 'ROUTER') {
            const active = activeScreens[n.id];
            for (const c of (n.kind.body?.body_kind === 'children' ? n.kind.body.value : [])) {
              if (c !== active) inactiveScreens.add(c);
            }
          }
        }
        for (const n of bundle.program.nodes) {
          const ui = n.kind;
          if (ui?.node_type !== 'ui' || ui.widget === 'INP' || inactiveScreens.has(n.id)) continue;
          const matching = (ui.events || []).filter(ev => ev.event.startsWith('key:') && normalizeKeyComboJs(ev.event.slice(4)) === combo);
          if (matching.length) {
            e.preventDefault();
            for (const evName of new Set(matching.map(m => m.event))) {
              await runNodeEvent(ui, evName, null);
            }
          }
        }
      };
      window.addEventListener('keydown', window.__aionKeyHandler);
    }

    function showToast(msg) {
      const el = document.getElementById('toast');
      el.textContent = msg;
      el.style.display = 'block';
      clearTimeout(window._toastTimer);
      window._toastTimer = setTimeout(() => el.style.display = 'none', 3000);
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

    function compileTemplate(str) {
      let parts = tplCache.get(str);
      if (parts) return parts;
      if (str.indexOf('{') === -1) {
        parts = [str];
        tplCache.set(str, parts);
        return parts;
      }
      parts = [];
      const re = /\{([^{}]+)\}/g;
      let last = 0, m;
      while ((m = re.exec(str)) !== null) {
        if (m.index > last) parts.push(str.slice(last, m.index));
        const expr = m[1].trim();
        const fnMatch = /^([A-Z_][A-Z0-9_]*)\((.*)\)$/.exec(expr);
        if (fnMatch) {
          parts.push({ k: 'fn', raw: m[0], fn: fnMatch[1], args: splitTplArgs(fnMatch[2]) });
        } else {
          parts.push({ k: 'val', raw: m[0], expr });
        }
        last = m.index + m[0].length;
      }
      if (last < str.length) parts.push(str.slice(last));
      tplCache.set(str, parts);
      return parts;
    }

    function resolveText(tpl, itemCtx) {
      const s = String(tpl ?? '');
      if (s.indexOf('{') === -1) return s;
      if (typeof computedGraph !== 'undefined' && computedGraph.dirty.size > 0 && s.includes('#C')) {
        recomputeComputedSignals();
      }
      const parts = compileTemplate(s);
      let out = '';
      for (let i = 0; i < parts.length; i++) {
        const p = parts[i];
        if (typeof p === 'string') { out += p; continue; }
        if (p.k === 'fn') {
          const fn = p.fn;
          const args = p.args.map(a => evalTplVal(a, itemCtx));
          if (fn === 'FMT_MONEY') { out += aionFmtMoney(args[0] ?? 0, args[1]); continue; }
          if (fn === 'FMT_TIME') { out += aionFmtTime(args[0] ?? 0); continue; }
          if (fn === 'FMT_DATE') { out += aionFmtDate(args[0] ?? '', args[1]); continue; }
          if (fn === 'ROUND') { const n = Number(args[0] ?? 0) || 0, d = Math.max(0, Math.trunc(Number(args[1] ?? 0) || 0)), f = Math.pow(10, d); out += String(Math.round(n * f) / f); continue; }
          if (fn === 'ABS') { out += String(Math.abs(Number(args[0] ?? 0) || 0)); continue; }
          if (fn === 'FLOOR') { out += String(Math.floor(Number(args[0] ?? 0) || 0)); continue; }
          if (fn === 'CEIL') { out += String(Math.ceil(Number(args[0] ?? 0) || 0)); continue; }
          if (fn === 'UPPER') { out += String(args[0] ?? '').toUpperCase(); continue; }
          if (fn === 'LOWER') { out += String(args[0] ?? '').toLowerCase(); continue; }
          if (fn === 'TRIM') { out += String(args[0] ?? '').trim(); continue; }
          if (fn === 'TO_STR') { out += String(args[0] ?? ''); continue; }
          if (fn === 'JSON_STRINGIFY') { const v = args[0]; try { const r = JSON.stringify(v === undefined ? null : v); out += (r === undefined ? 'null' : r); } catch { out += 'null'; } continue; }
          const fallbackVal = evalTplVal(p.raw.slice(1, -1).trim(), itemCtx);
          out += fallbackVal === undefined ? p.raw : (fallbackVal === null ? '' : (typeof fallbackVal === 'object' ? JSON.stringify(fallbackVal) : String(fallbackVal)));
          continue;
        }
        const val = evalTplVal(p.expr, itemCtx);
        if (val === undefined) out += p.raw;
        else if (val !== null) out += (typeof val === 'object') ? JSON.stringify(val) : String(val);
      }
      return out;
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
        if (v.object?.kind?.expr_kind === 'node_ref' && typeof v.object.kind.value === 'string' && /^#E(?!XT)[A-Za-z0-9_]+$/.test(v.object.kind.value)) {
          return v.field;
        }
        const obj = evalExpr(v.object, resObj, itemCtx);
        return obj && typeof obj === 'object' ? obj[v.field] : null;
      }
      if (k === 'object') {
        const obj = {};
        for (const [key, valExpr] of v) obj[key] = evalExpr(valExpr, resObj, itemCtx);
        return obj;
      }
      if (k === 'list') return (v || []).map(x => evalExpr(x, resObj, itemCtx));
      if (k === 'call') {
        const cn = v.callee?.kind?.value;
        const evArgs = (v.args || []).map(a => evalExpr(a, resObj, itemCtx));
        if (cn === 'LIST_PUSH') return [...(Array.isArray(evArgs[0]) ? evArgs[0] : []), evArgs[1]];
        if (cn === 'UID') return 'id' + Date.now().toString(36) + Math.random().toString(36).slice(2, 8);
        if (cn === 'MODULE_LOADED') return loadedModules.has(String(evArgs[0] ?? ''));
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
          let cnt = 0;
          for (let i = 0; i < arr.length; i++) {
            const el = arr[i];
            if (el && typeof el === 'object' && el[wf] == mv) cnt++;
          }
          return cnt;
        }
        if (cn === 'MIN') return Math.min(Number(evArgs[0]) || 0, Number(evArgs[1]) || 0);
        if (cn === 'MAX') return Math.max(Number(evArgs[0]) || 0, Number(evArgs[1]) || 0);
        if (cn === 'CLAMP') {
          const val = Number(evArgs[0]) || 0;
          const lo = Number(evArgs[1]) || 0;
          const hi = Number(evArgs[2]) || 0;
          return Math.min(Math.max(val, Math.min(lo, hi)), Math.max(lo, hi));
        }
        if (cn === 'CANVAS_TO_PNG') {
          const rawArg = k.args?.[0]?.kind;
          const targetId = rawArg?.expr_kind === 'node_ref' ? rawArg.value : String(evArgs[0] ?? '');
          return aionCanvasToPng(targetId);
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
        if (cn.endsWith('.is_online')) return typeof navigator !== 'undefined' ? Boolean(navigator.onLine) : true;
        if (cn.endsWith('.status')) return (typeof navigator !== 'undefined' && !navigator.onLine) ? 'offline' : 'online';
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
        if (cn === 'PARSE_DATE') {
          return aionParseDate(evArgs[0], evArgs[1]);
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
        if (cn === 'REPLACE') return String(evArgs[0] ?? '').split(String(evArgs[1] ?? '')).join(String(evArgs[2] ?? ''));
        if (cn === 'SPLIT') return String(evArgs[0] ?? '').split(String(evArgs[1] ?? ''));
        if (cn === 'JOIN') return Array.isArray(evArgs[0]) ? evArgs[0].map(v => String(v ?? '')).join(String(evArgs[1] ?? ',')) : '';
        if (cn === 'REGEX_MATCH') { try { return new RegExp(String(evArgs[1] ?? '')).test(String(evArgs[0] ?? '')); } catch { return false; } }
        if (cn === 'REGEX_REPLACE') { try { return String(evArgs[0] ?? '').replace(new RegExp(String(evArgs[1] ?? ''), 'g'), String(evArgs[2] ?? '')); } catch { return String(evArgs[0] ?? ''); } }
        if (cn === 'REGEX_FIND') { try { return String(evArgs[0] ?? '').match(new RegExp(String(evArgs[1] ?? ''), 'g')) || []; } catch { return []; } }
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
        if (cn === 'BASE64_ENCODE') return aionBase64Encode(evArgs[0]);
        if (cn === 'BASE64_DECODE') return aionBase64Decode(evArgs[0]);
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
        if (cn === 'JSON_PARSE') {
          const raw = evArgs[0];
          if (raw === null || raw === undefined) return {};
          const s = String(raw).trim();
          if (!s) return {};
          try {
            const parsed = JSON.parse(s);
            if (evArgs.length >= 2 && (parsed === null || typeof parsed !== 'object' || Array.isArray(parsed))) return {};
            return parsed;
          } catch {
            return {};
          }
        }
        if (cn === 'JSON_STRINGIFY') {
          const v = evArgs[0];
          if (v === undefined || v === null) return 'null';
          try {
            const res = JSON.stringify(v);
            return res === undefined ? 'null' : res;
          } catch {
            return 'null';
          }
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
          if (x instanceof Uint8Array || ArrayBuffer.isView(x)) return x.byteLength;
          if (x instanceof ArrayBuffer) return x.byteLength;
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
        if (v.op === 'Coalesce') {
          const l = evalExpr(v.left, resObj, itemCtx);
          return (l !== null && l !== undefined) ? l : evalExpr(v.right, resObj, itemCtx);
        }
        const l = evalExpr(v.left, resObj, itemCtx);
        const r = evalExpr(v.right, resObj, itemCtx);
        switch (v.op) {
          case 'Add': return (typeof l === 'string' || typeof r === 'string') ? (String(l ?? '') + String(r ?? '')) : ((Number(l) || 0) + (Number(r) || 0));
          case 'Sub': return (Number(l) || 0) - (Number(r) || 0);
          case 'Mul': return (Number(l) || 0) * (Number(r) || 0);
          case 'Div': return Number(r) ? (Number(l) / Number(r)) : 0;
          case 'Mod': return Number(r) ? (Number(l) % Number(r)) : 0;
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

      const depsById = new Map();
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
        depsById.set(cid, deps);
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
      if (typeof aionMarkComputedDirtyOverride === 'function') {
        return aionMarkComputedDirtyOverride(sigId);
      }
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
          if (typeof dirtySignals !== 'undefined') dirtySignals.add(cid);
          stack.push(cid);
        }
      }
    }

    function ensureComputedFresh(sigId) {
      if (typeof aionEnsureComputedFreshOverride === 'function') {
        return aionEnsureComputedFreshOverride(sigId);
      }
      if (computedGraph.dirty.has(sigId)) {
        recomputeComputedSignals();
      }
    }

    function recomputeComputedSignals() {
      if (typeof aionRecomputeComputedOverride === 'function') {
        return aionRecomputeComputedOverride(arguments[0]);
      }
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

    function refreshActiveLists() {
      for (const ctrl of activeListControllers.values()) {
        const nextItems = Array.isArray(signals[ctrl.listSig]) ? signals[ctrl.listSig] : [];
        ctrl.updateItems(nextItems);
      }
    }

    function updateSignalsUI() {
      recomputeComputedSignals();
      syncThemeCssVars();
      if (typeof document !== 'undefined' && typeof document.querySelectorAll === 'function') {
        for (const el of document.querySelectorAll('[data-template]')) {
          const nextText = resolveText(el.dataset.template, null);
          if (el.textContent !== nextText) el.textContent = nextText;
        }
        for (const el of document.querySelectorAll('[data-aion-tooltip-tpl], [data-aion-tooltip-sig]')) {
          const nextTip = el.dataset.aionTooltipSig
            ? String(sigVal(el.dataset.aionTooltipSig) ?? '')
            : resolveText(el.dataset.aionTooltipTpl, null);
          if (nextTip) {
            el.setAttribute('data-aion-tooltip', nextTip);
            el.setAttribute('title', nextTip);
          } else {
            el.removeAttribute('data-aion-tooltip');
            el.removeAttribute('title');
          }
          if (aionTooltipTarget === el) {
            if (nextTip) showAionTooltip(el);
            else hideAionTooltip();
          }
        }
      }
      if (typeof aionAfterSignalsUI === 'function') aionAfterSignalsUI();
    }

    function refreshReactiveUI() {
      updateSignalsUI();
      refreshActiveLists();
    }


    async function runNodeEvent(ui, evName, itemCtx, skipRender) {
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
        if (!act || depth > 64 || state.aborted) return;
        if (act.action_kind === 'block') {
          const childCtx = { ...(ctx || {}), locals: { ...(ctx?.locals || {}) } };
          await execActionList(act.actions, childCtx, depth + 1);
          return;
        }
        if (act.action_kind === 'let' || act.action_kind === 'assign_local') {
          if (!ctx.locals) ctx.locals = {};
          const extCall = extractExtMemberCall(act.value);
          if (extCall) {
            const evArgs = extCall.args.map(a => evalExpr(a, null, ctx));
            try {
              ctx.locals[act.name] = await invokeClientExt(extCall.alias, extCall.method, evArgs);
            } catch (err) {
              await triggerErrHandler(ui, evName, err, ctx);
              state.aborted = true;
            }
            return;
          }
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
          const actNode = actionMap[actId] || (bundle?.program?.nodes || []).find(n => n.id === actId && n.kind?.node_type === 'action');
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
              const deferredMod = aionFindDeferredModuleByEntry(target);
              if (deferredMod && !loadedModules.has(deferredMod)) {
                try {
                  await aionLoadModule(deferredMod);
                } catch (err) {
                  await triggerErrHandler(ui, evName, err, itemCtx);
                  state.aborted = true;
                  return;
                }
              }
              flushPersisted();
              navigateTo(target);
              state.needsRender = false;
            }
            return;
          }
          if (act.name === 'LOAD_MODULE') {
            const modName = String(evalExpr(act.args?.[0], null, itemCtx) ?? '');
            try {
              await aionLoadModule(modName);
              state.needsRender = true;
            } catch (err) {
              await triggerErrHandler(ui, evName, err, itemCtx);
              state.aborted = true;
            }
            return;
          }
          if (act.name === 'UNLOAD_MODULE') {
            const modName = String(evalExpr(act.args?.[0], null, itemCtx) ?? '');
            aionUnloadModule(modName, false);
            state.needsRender = false;
            return;
          }
          if (act.name === 'UNLOAD_MODULES') {
            const clearPersist = act.args?.[0] ? Boolean(evalExpr(act.args[0], null, itemCtx)) : false;
            aionUnloadAllModules(clearPersist);
            state.needsRender = false;
            return;
          }
          if (act.name === 'BEEP') { aionBeep(); return; }
          if (act.name === 'CLIPBOARD') {
            const txt = evalExpr(act.args?.[0], null, itemCtx);
            aionClipboard(txt);
            return;
          }
          if (act.name === 'DOWNLOAD') {
            const evArg = (idx) => evalExpr(act.args?.[idx], null, itemCtx);
            aionDownloadBlob(evArg(0), act.args?.[1] ? evArg(1) : undefined, act.args?.[2] ? evArg(2) : undefined);
            return;
          }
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
              const cur = getMutableSignalArray(sigId);
              cur[idx] = val;
              setSignalSafe(sigId, cur);
              state.needsRender = true;
            }
            return;
          }
          if (act.name === 'PUSH') {
            const sigId = act.args?.[0]?.kind?.value;
            const elem = evalExpr(act.args?.[1], null, itemCtx);
            if (sigId) {
              const cur = getMutableSignalArray(sigId);
              cur.push(elem);
              setSignalSafe(sigId, cur);
              state.needsRender = true;
            }
            return;
          }
          if (act.name === 'REMOVE') {
            const sigId = act.args?.[0]?.kind?.value;
            const target = evalExpr(act.args?.[1], null, itemCtx);
            if (sigId && Array.isArray(signals[sigId])) {
              const cur = getMutableSignalArray(sigId);
              if (typeof target === 'number') cur.splice(target, 1);
              else { const idx = cur.indexOf(target); if (idx >= 0) cur.splice(idx, 1); }
              setSignalSafe(sigId, cur);
              state.needsRender = true;
            }
            return;
          }
          if (act.name === 'UPDATE_WHERE') {
            const sigId = act.args?.[0]?.kind?.value;
            const field = String(evalExpr(act.args?.[1], null, itemCtx) ?? '');
            const matchVal = evalExpr(act.args?.[2], null, itemCtx);
            if (sigId && Array.isArray(signals[sigId])) {
              setSignalSafe(sigId, signals[sigId].map((el) => {
                if (el && typeof el === 'object' && el[field] === matchVal) {
                  const curCtx = { ...(itemCtx || {}), cur: el };
                  const patch = evalExpr(act.args?.[3], null, curCtx);
                  if (patch && typeof patch === 'object') {
                    return { ...el, ...patch };
                  }
                }
                return el;
              }));
              state.needsRender = true;
            }
            return;
          }
          if (act.name === 'REMOVE_WHERE') {
            const sigId = act.args?.[0]?.kind?.value;
            const field = String(evalExpr(act.args?.[1], null, itemCtx) ?? '');
            const matchVal = evalExpr(act.args?.[2], null, itemCtx);
            if (sigId && Array.isArray(signals[sigId])) {
              setSignalSafe(sigId, signals[sigId].filter((el) => !(el && typeof el === 'object' && el[field] === matchVal)));
              state.needsRender = true;
            }
            return;
          }
          if (act.name === 'TOGGLE_ITEM') {
            const sigId = act.args?.[0]?.kind?.value;
            const val = evalExpr(act.args?.[1], null, itemCtx);
            if (sigId) {
              const cur = getMutableSignalArray(sigId);
              const idx = cur.findIndex((el) => JSON.stringify(el) === JSON.stringify(val));
              if (idx >= 0) cur.splice(idx, 1);
              else cur.push(val);
              setSignalSafe(sigId, cur);
              state.needsRender = true;
            }
            return;
          }
          if (act.name === 'MAP_SET') {
            const sigId = act.args?.[0]?.kind?.value;
            const key = String(evalExpr(act.args?.[1], null, itemCtx) ?? '');
            const val = evalExpr(act.args?.[2], null, itemCtx);
            if (sigId) {
              const cur = (signals[sigId] && typeof signals[sigId] === 'object' && !Array.isArray(signals[sigId])) ? { ...signals[sigId] } : {};
              cur[key] = val;
              setSignalSafe(sigId, cur);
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
        if (act.action_kind === 'set') {
          const extCall = extractExtMemberCall(act.value);
          let nextVal;
          const setCallKind = act.value?.kind;
          const setCallVal = setCallKind?.expr_kind === 'call' ? (setCallKind.value || setCallKind) : null;
          if (setCallVal?.callee?.kind?.expr_kind === 'ident' && setCallVal.callee.kind.value === 'LIST_PUSH' && setCallVal.args?.[0]?.kind?.expr_kind === 'node_ref' && setCallVal.args[0].kind.value === act.signal) {
            const elem = evalExpr(setCallVal.args?.[1], null, itemCtx);
            const cur = getMutableSignalArray(act.signal);
            cur.push(elem);
            nextVal = cur;
          } else if (setCallVal?.callee?.kind?.expr_kind === 'ident' && (setCallVal.callee.kind.value === 'PICK_FILE' || setCallVal.callee.kind.value === 'PICK_FILES')) {
            const isMulti = setCallVal.callee.kind.value === 'PICK_FILES';
            const acc = setCallVal.args?.[0] ? evalExpr(setCallVal.args[0], null, itemCtx) : undefined;
            nextVal = await aionPickFiles(acc, isMulti);
          } else if (extCall) {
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
          setSignalSafe(act.signal, coerceVal(act.signal, nextVal));
          state.needsRender = true;
          return;
        }
        if (act.action_kind === 'toast') {
          showToast(resolveText(String(evalExpr(act.message, null, itemCtx) ?? ''), itemCtx));
          return;
        }
        if (act.action_kind === 'call') {
          const apiNode = apiMap[act.api] || bundle.program.nodes.find(n => n.id === act.api)?.kind;
          if (!apiNode) return;
          const payload = evalExpr(act.payload, null, itemCtx) || {};
          const srvNode = srvMap[apiNode.srv_ref] || bundle.program.nodes.find(n => n.id === apiNode.srv_ref)?.kind;
          const isRemote = srvNode?.node_type === 'srv' && String(srvNode.protocol || '').toUpperCase() === 'REMOTE';
          let base = (window.__AION_API_BASE_URL__ || bundle.apiBaseUrl || '').replace(/\/+$/, '');
          if (isRemote) {
            const urlProp = (srvNode.props || []).find(p => p.key === 'url')?.value;
            if (urlProp) base = String(urlProp).replace(/\/+$/, '');
          }
          const buildHeaders = (isProto, isMultipart) => {
            const headers = isMultipart
              ? { 'Accept': 'application/json' }
              : { 'Content-Type': 'application/json', 'Accept': 'application/json' };
            if (isRemote) {
              const authProp = (srvNode.props || []).find(p => p.key === 'auth')?.value;
              if (typeof authProp === 'string' && authProp) {
                if (authProp.startsWith('#S') || authProp.startsWith('#C')) {
                  const tok = sigVal(authProp);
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
            if (isProto && !isMultipart) {
              headers['Content-Type'] = 'application/x-protobuf';
              headers['Accept'] = 'application/x-protobuf';
            }
            return headers;
          };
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
            const isMultipart = Boolean((apiNode.props || []).find(p => p.key === 'multipart')?.value)
              || Object.values(remaining).some(v => v instanceof Blob || (v && typeof v === 'object' && 'bytes' in v && 'name' in v));
            const isProto = !isMultipart && Boolean(
              (apiNode.props || []).find(p => p.key === 'proto')?.value
              ?? (srvNode && srvNode.props || []).find(p => p.key === 'proto')?.value
            );
            const nodeMap = isProto
              ? Object.fromEntries(((bundle && bundle.program && bundle.program.nodes) || []).map(n => [n.id, n.kind]))
              : null;
            const makeReqBody = () => (method === 'GET' || method === 'DELETE')
              ? undefined
              : (isMultipart
                  ? aionBuildMultipartBody(remaining)
                  : (isProto ? aionEncodeProtoIn(act.api, remaining, apiNode.input_fields, nodeMap) : JSON.stringify(remaining)));
            let resp = await fetch(finalUrl, {
              method,
              headers: buildHeaders(isProto, isMultipart),
              body: makeReqBody()
            });
            const on401Act = isRemote && ((srvNode.props || []).find(p => p.key === 'on_401' || p.key === 'refresh')?.value);
            if (resp.status === 401 && typeof on401Act === 'string' && on401Act.startsWith('#ACT') && !itemCtx?.__aion401Retry) {
              if (!window.__aionRefreshInFlight) {
                window.__aionRefreshInFlight = runNodeEvent(
                  { events: [{ event: '__on_401', action: { action_kind: 'generic', name: 'RUN', args: [{ kind: { value: on401Act } }] } }] },
                  '__on_401',
                  { ...(itemCtx || {}), __aion401Retry: true }
                ).finally(() => { window.__aionRefreshInFlight = null; });
              }
              await window.__aionRefreshInFlight;
              resp = await fetch(finalUrl, {
                method,
                headers: buildHeaders(isProto, isMultipart),
                body: makeReqBody()
              });
            }
            const ct = (resp.headers.get('content-type') || '').toLowerCase();
            let data;
            if (isProto && ct.includes('protobuf')) {
              data = aionDecodeProtoOut(act.api, new Uint8Array(await resp.arrayBuffer()), apiNode.output, nodeMap);
            } else if (resp.ok && aionIsBinaryResponse(ct, apiNode)) {
              const u8 = new Uint8Array(await resp.arrayBuffer());
              data = {
                bytes: Array.from(u8),
                mime: ct.split(';')[0].trim() || 'application/octet-stream',
                name: aionFilenameFromDisposition(resp.headers.get('content-disposition')) || 'download'
              };
            } else {
              data = await resp.json().catch(() => ({}));
            }
            const acceptStatus = (apiNode.props || []).find(p => p.key === 'accept_status')?.value;
            const isAccepted = resp.ok || (Array.isArray(acceptStatus) && acceptStatus.includes(resp.status));
            if (!isAccepted) {
              const httpErr = new Error((data && data.error) || ('HTTP ' + resp.status));
              httpErr.status = resp.status;
              httpErr.body = data;
              throw httpErr;
            }
            if (typeof aionOnApiResult === 'function') aionOnApiResult(act.api, data);
            if (act.bind) {
              const nextVal = evalExpr(act.bind.value, data, itemCtx);
              setSignalSafe(act.bind.signal, (nextVal === undefined || nextVal === null) ? defaultValForSignal(act.bind.signal) : nextVal);
              state.needsRender = true;
            }
          } catch (err) {
            await triggerErrHandler(ui, evName, err, itemCtx);
            state.aborted = true;
          }
        }
      }

      beginSignalBatch();
      try {
        for (const handler of handlers) {
          if (handler.guard && !truthy(evalExpr(handler.guard, null, itemCtx))) continue;
          state.aborted = false;
          const rootCtx = { ...(itemCtx || {}), locals: { ...(itemCtx?.locals || {}) } };
          try {
            await execAction(handler.action, rootCtx, 0);
          } catch (e) {
            aionReportError(e, { node_id: ui._nid || null, event: evName, action: handler.action?.name || handler.action?.action_kind || null });
            throw e;
          }
        }
      } finally {
        endSignalBatch();
      }

      if (state.needsRender) {
        recomputeComputedSignals();
        savePersisted();
        if (!skipRender) renderStage();
      }
    }

    async function handleNodeClick(ui) { return runNodeEvent(ui, 'tap', null); }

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
      fg.addEventListener('click', ev => {
        if (moved) { moved = false; ev.stopPropagation(); ev.preventDefault(); }
        else if (x !== 0) { setX(0, true); ev.stopPropagation(); ev.preventDefault(); }
      }, true);
      return wrap;
    }

    function createDragHandle() {
      const h = document.createElement('div');
      h.className = 'aion-drag-handle';
      h.setAttribute('role', 'button');
      h.setAttribute('aria-label', 'Reordenar');
      h.setAttribute('title', 'Arrastra para reordenar');
      h.tabIndex = 0;
      const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
      svg.setAttribute('viewBox', '0 0 16 16');
      svg.setAttribute('width', '16');
      svg.setAttribute('height', '16');
      svg.setAttribute('fill', 'none');
      svg.setAttribute('stroke', 'currentColor');
      svg.setAttribute('stroke-width', '2');
      svg.setAttribute('stroke-linecap', 'round');
      svg.style.pointerEvents = 'none';
      const l1 = document.createElementNS('http://www.w3.org/2000/svg', 'line');
      l1.setAttribute('x1', '3'); l1.setAttribute('y1', '5.5'); l1.setAttribute('x2', '13'); l1.setAttribute('y2', '5.5');
      const l2 = document.createElementNS('http://www.w3.org/2000/svg', 'line');
      l2.setAttribute('x1', '3'); l2.setAttribute('y1', '10.5'); l2.setAttribute('x2', '13'); l2.setAttribute('y2', '10.5');
      svg.appendChild(l1);
      svg.appendChild(l2);
      h.appendChild(svg);
      return h;
    }

    function wrapReorderRow(rowEl, index, showHandle) {
      const rWrap = document.createElement('div');
      rWrap.className = 'aion-reorder-row';
      rWrap.dataset.aionIdx = String(index);
      if (showHandle) rWrap.appendChild(createDragHandle());
      rowEl.classList.add('aion-reorder-body');
      rowEl.style.flex = '1 1 auto';
      rowEl.style.minWidth = '0';
      rWrap.appendChild(rowEl);
      return rWrap;
    }

    function attachListReorder(listEl, opts) {
      let pending = null;
      let active = null;
      let ghost = null;
      let indicator = null;
      let scrollRaf = 0;
      let suppressClick = false;
      const LONG_PRESS_MS = 180;
      const INTERACTIVE_SEL = 'button, input, select, textarea, a, .aion-btn, .aion-inp, .aion-sel, [contenteditable="true"]';

      const clearTimer = () => {
        if (pending && pending.timer) {
          clearTimeout(pending.timer);
          pending.timer = 0;
        }
      };

      const syncDraggingClass = (fromIdx) => {
        const container = opts.getItemsContainer();
        if (!container) return;
        for (const ch of container.children) {
          if (!ch.classList) continue;
          const isMatch = fromIdx >= 0 && ch.dataset && Number(ch.dataset.aionIdx) === fromIdx;
          ch.classList.toggle('aion-dragging', isMatch);
        }
      };

      const computeTarget = () => {
        if (!active || !indicator) return;
        const items = opts.getItems();
        const container = opts.getItemsContainer();
        const scrollEl = opts.getScrollEl() || listEl;
        if (!container || !items.length) return;
        const rows = [];
        for (const ch of container.children) {
          if (!ch.dataset || ch.dataset.aionIdx === undefined) continue;
          const idx = Number(ch.dataset.aionIdx);
          if (!Number.isInteger(idx)) continue;
          rows.push({ idx, rect: ch.getBoundingClientRect() });
        }
        rows.sort((a, b) => a.idx - b.idx);
        if (!rows.length) return;

        const clipRect = scrollEl.getBoundingClientRect();
        const gap = Number(opts.gapPx || 0);
        const isRow = Boolean(opts.isRow);
        const is2D = Boolean(opts.isGrid || opts.isWrap);
        let insertPos = rows[rows.length - 1].idx + 1;
        let lineX = 0, lineY = 0, lineW = 0, lineH = 0;

        if (is2D) {
          let chosen = null;
          let bestDist = Infinity;
          for (const r of rows) {
            const cy = r.rect.top + r.rect.height / 2;
            const cx = r.rect.left + r.rect.width / 2;
            const dy = Math.abs(active.lastY - cy);
            const dx = Math.abs(active.lastX - cx);
            const inBand = active.lastY >= r.rect.top - gap / 2 && active.lastY <= r.rect.bottom + gap / 2;
            const score = inBand ? dx : (dy * 1000 + dx);
            if (score < bestDist) {
              bestDist = score;
              chosen = r;
            }
          }
          if (chosen) {
            const after = active.lastX >= chosen.rect.left + chosen.rect.width / 2;
            insertPos = after ? chosen.idx + 1 : chosen.idx;
            lineX = after ? (chosen.rect.right + gap / 2 - 1.5) : (chosen.rect.left - gap / 2 - 1.5);
            lineY = Math.max(clipRect.top, chosen.rect.top);
            lineW = 3;
            lineH = Math.max(12, Math.min(clipRect.bottom, chosen.rect.bottom) - lineY);
          }
        } else if (isRow) {
          let placed = false;
          for (let i = 0; i < rows.length; i++) {
            const r = rows[i];
            const midX = r.rect.left + r.rect.width / 2;
            if (active.lastX < midX) {
              insertPos = r.idx;
              lineX = i > 0 ? ((rows[i - 1].rect.right + r.rect.left) / 2 - 1.5) : (r.rect.left - gap / 2 - 1.5);
              placed = true;
              break;
            }
          }
          if (!placed) {
            const last = rows[rows.length - 1];
            insertPos = last.idx + 1;
            lineX = last.rect.right + gap / 2 - 1.5;
          }
          lineX = Math.max(clipRect.left, Math.min(clipRect.right - 3, lineX));
          lineY = clipRect.top + 2;
          lineW = 3;
          lineH = Math.max(0, clipRect.height - 4);
        } else {
          let placed = false;
          for (let i = 0; i < rows.length; i++) {
            const r = rows[i];
            const midY = r.rect.top + r.rect.height / 2;
            if (active.lastY < midY) {
              insertPos = r.idx;
              lineY = i > 0 ? ((rows[i - 1].rect.bottom + r.rect.top) / 2 - 1.5) : (r.rect.top - gap / 2 - 1.5);
              placed = true;
              break;
            }
          }
          if (!placed) {
            const last = rows[rows.length - 1];
            insertPos = last.idx + 1;
            lineY = last.rect.bottom + gap / 2 - 1.5;
          }
          lineY = Math.max(clipRect.top, Math.min(clipRect.bottom - 3, lineY));
          lineX = clipRect.left + 2;
          lineW = Math.max(0, clipRect.width - 4);
          lineH = 3;
        }

        indicator.style.left = lineX + 'px';
        indicator.style.top = lineY + 'px';
        indicator.style.width = lineW + 'px';
        indicator.style.height = lineH + 'px';
        const target = active.fromIdx < insertPos ? insertPos - 1 : insertPos;
        active.targetIdx = Math.max(0, Math.min(items.length - 1, target));
      };

      const updateGhostPos = () => {
        if (!active || !ghost) return;
        ghost.style.left = (active.lastX - active.offsetX) + 'px';
        ghost.style.top = (active.lastY - active.offsetY) + 'px';
      };

      const stopAutoScroll = () => {
        if (scrollRaf) {
          cancelAnimationFrame(scrollRaf);
          scrollRaf = 0;
        }
      };

      const autoScrollTick = () => {
        if (!active) { scrollRaf = 0; return; }
        const scrollEl = opts.getScrollEl() || listEl;
        const sRect = scrollEl.getBoundingClientRect();
        const isRow = Boolean(opts.isRow);
        const span = isRow ? sRect.width : sRect.height;
        const zone = Math.min(48, Math.max(24, span * 0.2));
        const maxSpeed = 14;
        let delta = 0;
        if (isRow) {
          if (active.lastX < sRect.left + zone && scrollEl.scrollLeft > 0) {
            delta = -Math.ceil(((sRect.left + zone - active.lastX) / zone) * maxSpeed);
          } else if (active.lastX > sRect.right - zone && scrollEl.scrollLeft + scrollEl.clientWidth < scrollEl.scrollWidth) {
            delta = Math.ceil(((active.lastX - (sRect.right - zone)) / zone) * maxSpeed);
          }
          if (delta !== 0) {
            scrollEl.scrollLeft += delta;
            computeTarget();
          }
        } else {
          if (active.lastY < sRect.top + zone && scrollEl.scrollTop > 0) {
            delta = -Math.ceil(((sRect.top + zone - active.lastY) / zone) * maxSpeed);
          } else if (active.lastY > sRect.bottom - zone && scrollEl.scrollTop + scrollEl.clientHeight < scrollEl.scrollHeight) {
            delta = Math.ceil(((active.lastY - (sRect.bottom - zone)) / zone) * maxSpeed);
          }
          if (delta !== 0) {
            scrollEl.scrollTop += delta;
            computeTarget();
          }
        }
        scrollRaf = requestAnimationFrame(autoScrollTick);
      };

      const onWindowTouchMove = (ev) => {
        if (active && ev.cancelable) ev.preventDefault();
      };

      const detachWindowListeners = () => {
        window.removeEventListener('pointermove', onPointerMove);
        window.removeEventListener('pointerup', onPointerUp);
        window.removeEventListener('pointercancel', onPointerCancel);
        window.removeEventListener('touchmove', onWindowTouchMove);
      };

      const finish = (commit) => {
        clearTimer();
        stopAutoScroll();
        detachWindowListeners();
        const finished = active;
        active = null;
        pending = null;
        if (ghost) { ghost.remove(); ghost = null; }
        if (indicator) { indicator.remove(); indicator = null; }
        if (document.body) document.body.classList.remove('aion-is-reordering');
        syncDraggingClass(-1);
        if (finished) {
          suppressClick = true;
          setTimeout(() => { suppressClick = false; }, 0);
          if (commit && finished.targetIdx !== undefined && finished.targetIdx !== finished.fromIdx) {
            opts.onDrop(finished.fromIdx, finished.targetIdx);
          }
        }
      };

      const startDrag = () => {
        if (!pending || active) return;
        clearTimer();
        const rowEl = pending.rowEl;
        const rect = rowEl.getBoundingClientRect();
        active = {
          pointerId: pending.pointerId,
          fromIdx: pending.fromIdx,
          lastX: pending.lastX,
          lastY: pending.lastY,
          offsetX: pending.lastX - rect.left,
          offsetY: pending.lastY - rect.top,
          targetIdx: pending.fromIdx,
        };
        pending = null;
        ghost = rowEl.cloneNode(true);
        ghost.removeAttribute('data-aion-idx');
        ghost.classList.add('aion-drag-ghost');
        ghost.style.width = rect.width + 'px';
        ghost.style.height = rect.height + 'px';
        ghost.style.margin = '0';
        ghost.style.boxSizing = 'border-box';
        document.body.appendChild(ghost);
        indicator = document.createElement('div');
        indicator.className = 'aion-drop-indicator' + ((opts.isRow || opts.isGrid || opts.isWrap) ? ' aion-drop-indicator-vert' : '');
        document.body.appendChild(indicator);
        document.body.classList.add('aion-is-reordering');
        syncDraggingClass(active.fromIdx);
        updateGhostPos();
        computeTarget();
        window.addEventListener('touchmove', onWindowTouchMove, { passive: false });
        scrollRaf = requestAnimationFrame(autoScrollTick);
      };

      const onPointerMove = (ev) => {
        if (active) {
          if (ev.pointerId !== active.pointerId) return;
          active.lastX = ev.clientX;
          active.lastY = ev.clientY;
          updateGhostPos();
          syncDraggingClass(active.fromIdx);
          computeTarget();
          return;
        }
        if (!pending || ev.pointerId !== pending.pointerId) return;
        pending.lastX = ev.clientX;
        pending.lastY = ev.clientY;
        const dist = Math.hypot(ev.clientX - pending.startX, ev.clientY - pending.startY);
        if (pending.onHandle) {
          if (dist >= 3) startDrag();
        } else if (pending.pointerType === 'touch' || pending.pointerType === 'pen') {
          if (dist > 8) finish(false);
        } else if (dist >= 6) {
          startDrag();
        }
      };

      const onPointerUp = (ev) => {
        if (active && ev.pointerId === active.pointerId) finish(true);
        else if (pending && ev.pointerId === pending.pointerId) finish(false);
      };

      const onPointerCancel = (ev) => {
        if ((active && ev.pointerId === active.pointerId) || (pending && ev.pointerId === pending.pointerId)) {
          finish(false);
        }
      };

      const onPointerDown = (ev) => {
        if (active || pending) return;
        if (ev.button !== undefined && ev.button !== 0) return;
        const target = ev.target;
        if (!target || typeof target.closest !== 'function') return;
        const rowEl = target.closest('.aion-reorder-row');
        const container = opts.getItemsContainer();
        if (!rowEl || !container || rowEl.parentElement !== container) return;
        const onHandle = Boolean(target.closest('.aion-drag-handle'));
        if (opts.useDragHandle && !onHandle) return;
        if (!onHandle && target.closest(INTERACTIVE_SEL)) return;
        const fromIdx = Number(rowEl.dataset.aionIdx);
        const items = opts.getItems();
        if (!Number.isInteger(fromIdx) || fromIdx < 0 || fromIdx >= items.length) return;
        if (onHandle && ev.cancelable) ev.preventDefault();
        pending = {
          pointerId: ev.pointerId,
          pointerType: ev.pointerType || 'mouse',
          startX: ev.clientX,
          startY: ev.clientY,
          lastX: ev.clientX,
          lastY: ev.clientY,
          fromIdx,
          rowEl,
          onHandle,
          timer: 0,
        };
        if (!onHandle && (pending.pointerType === 'touch' || pending.pointerType === 'pen')) {
          pending.timer = setTimeout(() => {
            if (pending && !active) startDrag();
          }, LONG_PRESS_MS);
        }
        window.addEventListener('pointermove', onPointerMove, { passive: true });
        window.addEventListener('pointerup', onPointerUp);
        window.addEventListener('pointercancel', onPointerCancel);
      };

      const onClickCapture = (ev) => {
        if (suppressClick) {
          suppressClick = false;
          ev.stopPropagation();
          ev.preventDefault();
        }
      };

      const onKeyDown = (ev) => {
        if (!ev.altKey) return;
        const target = ev.target;
        if (!target || typeof target.closest !== 'function') return;
        const handle = target.closest('.aion-drag-handle');
        if (!handle) return;
        const rowEl = handle.closest('.aion-reorder-row');
        const container = opts.getItemsContainer();
        if (!rowEl || !container || rowEl.parentElement !== container) return;
        const fromIdx = Number(rowEl.dataset.aionIdx);
        const items = opts.getItems();
        if (!Number.isInteger(fromIdx) || fromIdx < 0 || fromIdx >= items.length) return;
        const prevKey = opts.isRow ? 'ArrowLeft' : 'ArrowUp';
        const nextKey = opts.isRow ? 'ArrowRight' : 'ArrowDown';
        let toIdx = fromIdx;
        if (ev.key === prevKey) toIdx = Math.max(0, fromIdx - 1);
        else if (ev.key === nextKey) toIdx = Math.min(items.length - 1, fromIdx + 1);
        else return;
        if (toIdx === fromIdx) return;
        ev.preventDefault();
        ev.stopPropagation();
        opts.onDrop(fromIdx, toIdx);
      };

      listEl.addEventListener('pointerdown', onPointerDown);
      listEl.addEventListener('click', onClickCapture, true);
      listEl.addEventListener('keydown', onKeyDown);

      return {
        dispose() {
          finish(false);
          listEl.removeEventListener('pointerdown', onPointerDown);
          listEl.removeEventListener('click', onClickCapture, true);
          listEl.removeEventListener('keydown', onKeyDown);
        }
      };
    }

    function getResponsiveRaw(u, mob, tab, desk, fb, viewportW) {
      const vwCur = viewportW ?? Math.max(320, window.innerWidth || 1280);
      if (vwCur < 600) return getUiNamedRaw(u, mob) ?? (fb ? getUiNamedRaw(u, fb) : undefined);
      if (vwCur <= 1100) return getUiNamedRaw(u, tab) ?? getUiNamedRaw(u, desk) ?? (fb ? getUiNamedRaw(u, fb) : undefined);
      return getUiNamedRaw(u, desk) ?? (fb ? getUiNamedRaw(u, fb) : undefined);
    }

    function dimToCss(raw) {
      if (!raw) return null;
      if (raw.arg_kind === 'percent') return raw.value + '%';
      if (typeof raw.value === 'number') return raw.value + 'px';
      return null;
    }

    function applyResponsiveFlexLayout(el, u, viewportW) {
      const colsRaw = getResponsiveRaw(u, 'cols_mobile', 'cols_tablet', 'cols_desktop', 'cols', viewportW);
      const cols = colsRaw && Number(colsRaw.value) > 0 ? Math.round(Number(colsRaw.value)) : 0;
      const dirVal = getResponsiveRaw(u, 'dir_mobile', 'dir_tablet', 'dir_desktop', 'dir', viewportW)?.value ?? getUiArg(u, 'dir', 0);
      const isRow = dirVal === 'h' || dirVal === 'row';
      if (cols > 0) {
        el.style.display = 'grid';
        el.style.gridTemplateColumns = `repeat(${cols}, minmax(0, 1fr))`;
        el.style.alignContent = 'start';
      } else {
        el.style.display = 'flex';
        el.style.flexDirection = isRow ? 'row' : 'column';
        if (hasUiFlag(u, 'wrap')) el.style.flexWrap = 'wrap';
      }
      return { cols, isRow };
    }

    function renderDynamicNode(tplId, nodeMap, itemCtx) {
      const ui = nodeMap[tplId];
      if (!ui || ui.node_type !== 'ui') return null;
      if (!evalUiVisible(ui, signals, itemCtx)) return null;
      if (ui.widget === 'TXT') {
        const span = document.createElement('span');
        span.style.fontSize = (getUiArg(ui, 'size', 0) ?? 14) + 'px';
        span.style.fontWeight = String(getUiArg(ui, 'weight', 1) ?? 400);
        span.style.color = resolveColor(getUiArg(ui, 'color', 2), '#0F172A', itemCtx);
        const growArg = getUiArg(ui, 'grow', null);
        if (growArg !== undefined && growArg !== null && Number(growArg) > 0) {
          span.style.flexGrow = String(Number(growArg));
          span.style.flexShrink = '1';
          span.style.minWidth = '0';
        }
        const wArg = getUiNamedRaw(ui, 'w');
        if (wArg) {
          span.style.display = 'inline-block';
          span.style.boxSizing = 'border-box';
          if (wArg.arg_kind === 'percent') {
            span.style.width = wArg.value + '%';
            if (!(Number(growArg) > 0)) span.style.flexShrink = '0';
          } else if (typeof wArg.value === 'number') {
            span.style.width = wArg.value + 'px';
            if (!(wArg.value === 0 && Number(growArg) > 0) && !(Number(growArg) > 0)) span.style.flexShrink = '0';
          }
        }
        const maxWArg = getUiNamedRaw(ui, 'max_w');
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
        return applyTooltip(span, ui, itemCtx);
      }
      if (ui.widget === 'ICON') {
        const size = getUiArg(ui, 'size', 0) ?? 24;
        const color = resolveColor(getUiArg(ui, 'color', 1), '#0F172A', itemCtx);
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
        return applyTooltip(el, ui, itemCtx);
      }
      if (ui.widget === 'IMG') {
        const img = document.createElement('img');
        img.className = 'aion-node';
        img.style.pointerEvents = 'none';
        img.style.flexShrink = '0';
        img.style.boxSizing = 'border-box';
        const growArg = getUiArg(ui, 'grow', null);
        if (growArg !== undefined && growArg !== null && Number(growArg) > 0) {
          img.style.flexGrow = String(Number(growArg));
          img.style.flexShrink = '1';
          img.style.minWidth = '0';
        }
        const vwDyn = Math.max(320, window.innerWidth || 1280);
        const wArg = getResponsiveRaw(ui, 'w_mobile', 'w_tablet', 'w_desktop', 'w', vwDyn);
        const hArg = getUiNamedRaw(ui, 'h');
        const wPos = !wArg ? getUiArg(ui, 'w', 0) : undefined;
        const hPos = !hArg ? getUiArg(ui, 'h', 1) : undefined;
        const wCss = wArg ? dimToCss(wArg) : (wPos !== undefined && wPos !== null ? (typeof wPos === 'number' ? wPos + 'px' : String(wPos)) : null);
        const hCss = hArg ? dimToCss(hArg) : (hPos !== undefined && hPos !== null ? (typeof hPos === 'number' ? hPos + 'px' : String(hPos)) : null);
        if (wCss) img.style.width = wCss;
        if (hCss) img.style.height = hCss;
        const maxWArg = getUiNamedRaw(ui, 'max_w');
        if (maxWArg) img.style.maxWidth = dimToCss(maxWArg) || '';
        img.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 0) + 'px';
        img.style.objectFit = getUiArg(ui, 'fit', 3) === 'contain' ? 'contain' : 'cover';
        img.style.background = '#E2E8F0';
        const altRaw = getUiArg(ui, 'alt', null);
        img.alt = (altRaw && typeof altRaw === 'object' && altRaw.kind)
          ? String(evalExpr(altRaw, null, itemCtx) ?? '')
          : resolveText(String(altRaw ?? ''), itemCtx);
        const resolvedSrc = ui.body?.body_kind === 'text'
          ? resolveText(ui.body.value.template, itemCtx).trim()
          : '';
        if (!resolvedSrc) {
          img.style.display = 'none';
        } else {
          img.onerror = () => { img.style.display = 'none'; };
          img.src = resolvedSrc;
        }
        applyVisualExtras(img, ui, itemCtx);
        if ((ui.events || []).some(ev => ev.event === 'tap')) {
          img.style.pointerEvents = 'auto';
          img.style.cursor = 'pointer';
          img.addEventListener('click', e => {
            e.stopPropagation();
            runNodeEvent(ui, 'tap', itemCtx);
          });
        }
        return applyTooltip(img, ui, itemCtx);
      }
      if (ui.widget === 'BTN') {
        const btn = document.createElement('button');
        btn.className = 'aion-btn';
        btn.style.display = 'inline-flex';
        btn.style.alignItems = 'center';
        btn.style.justifyContent = 'center';
        btn.style.boxSizing = 'border-box';
        btn.style.flexShrink = '0';
        const growArg = getUiArg(ui, 'grow', null);
        if (growArg !== undefined && growArg !== null && Number(growArg) > 0) {
          btn.style.flexGrow = String(Number(growArg));
          btn.style.flexShrink = '1';
          btn.style.minWidth = '0';
        }
        const vwDyn = Math.max(320, window.innerWidth || 1280);
        const wArg = getUiNamedRaw(ui, 'w');
        const wRespOnly = getResponsiveRaw(ui, 'w_mobile', 'w_tablet', 'w_desktop', null, vwDyn);
        const wPos = (!wRespOnly && !wArg) ? getUiArg(ui, 'w', 0) : undefined;
        if (wRespOnly) {
          const cssW = dimToCss(wRespOnly);
          if (cssW) btn.style.width = cssW;
          if (wRespOnly.arg_kind !== 'percent' && wRespOnly.value === 0 && Number(growArg) > 0) btn.style.flexShrink = '1';
        } else if (wArg?.arg_kind === 'percent') btn.style.width = wArg.value + '%';
        else if (wArg && typeof wArg.value === 'number') {
          btn.style.width = wArg.value + 'px';
          if (wArg.value === 0 && Number(growArg) > 0) btn.style.flexShrink = '1';
        } else if (wPos !== undefined && wPos !== null) {
          btn.style.width = typeof wPos === 'number' ? (wPos + 'px') : String(wPos);
        } else {
          btn.style.width = 'auto';
        }
        const minWArg = getUiNamedRaw(ui, 'min_w');
        if (minWArg) btn.style.minWidth = dimToCss(minWArg) || '';
        const maxWArg = getUiNamedRaw(ui, 'max_w');
        if (maxWArg) btn.style.maxWidth = dimToCss(maxWArg) || '';
        const hArg = getUiNamedRaw(ui, 'h');
        if (hArg?.arg_kind === 'percent') btn.style.height = hArg.value + '%';
        else if (hArg && typeof hArg.value === 'number') btn.style.height = hArg.value + 'px';
        else btn.style.height = (getUiArg(ui, 'h', 1) ?? 32) + 'px';
        btn.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 6) + 'px';
        const isDisabled = applyBtnStyle(btn, ui, itemCtx);
        btn.onclick = (ev) => { ev.stopPropagation(); if (!isDisabled) runNodeEvent(ui, 'tap', itemCtx); };
        for (const ch of (ui.body?.body_kind === 'children' ? ui.body.value : [])) {
          const c = renderDynamicNode(ch, nodeMap, itemCtx);
          if (c) btn.appendChild(c);
        }
        return applyTooltip(btn, ui, itemCtx);
      }
      if (ui.widget === 'RING') {
        const size = Number(getUiArg(ui, 'size', 0) ?? 120);
        const thick = Number(getUiArg(ui, 'thickness', 1) ?? 10);
        const track = resolveColor(getUiArg(ui, 'track', 2), '#E2E8F0', itemCtx);
        const fillC = resolveColor(getUiArg(ui, 'fill', 3) ?? getUiArg(ui, 'color', null), '#2563EB', itemCtx);
        const bindArg = getUiArg(ui, 'bind', 4);
        let rawPct = 0;
        if (bindArg && typeof bindArg === 'object' && bindArg.kind) rawPct = evalExpr(bindArg, null, itemCtx);
        else if (typeof bindArg === 'string' && (bindArg.startsWith('#S') || bindArg.startsWith('#C'))) rawPct = sigVal(bindArg);
        else if (typeof bindArg === 'number') rawPct = bindArg;
        const pct = clampPct(rawPct);
        const el = document.createElement('div');
        el.className = 'aion-node aion-ring';
        el.style.position = 'relative';
        el.style.display = 'inline-flex';
        el.style.alignItems = 'center';
        el.style.justifyContent = 'center';
        el.style.width = size + 'px';
        el.style.height = size + 'px';
        el.style.flexShrink = '0';
        el.style.pointerEvents = 'none';
        el.style.borderRadius = '50%';
        const arc = document.createElement('div');
        arc.style.position = 'absolute';
        arc.style.inset = '0';
        arc.style.borderRadius = '50%';
        arc.style.background = 'conic-gradient(' + fillC + ' ' + (pct * 3.6) + 'deg, ' + track + ' 0)';
        const mask = 'radial-gradient(farthest-side, transparent calc(100% - ' + thick + 'px), #000 calc(100% - ' + thick + 'px))';
        arc.style.webkitMask = mask;
        arc.style.mask = mask;
        el.appendChild(arc);
        const lblRaw = getUiArg(ui, 'label', null);
        if (lblRaw !== undefined && lblRaw !== null && lblRaw !== '') {
          const lblTxt = (typeof lblRaw === 'object' && lblRaw.kind)
            ? String(evalExpr(lblRaw, null, itemCtx) ?? '')
            : resolveText(String(lblRaw), itemCtx);
          if (lblTxt) {
            const sp = document.createElement('span');
            sp.style.position = 'relative';
            sp.style.fontSize = Math.max(10, Math.round(size * 0.24)) + 'px';
            sp.style.fontWeight = '600';
            sp.style.color = resolveThemeTokenColor('text') || '#0F172A';
            sp.textContent = lblTxt;
            el.appendChild(sp);
          }
        }
        return applyTooltip(el, ui, itemCtx);
      }
      const div = document.createElement('div');
      div.style.boxSizing = 'border-box';
      div.style.flexShrink = '0';
      const vwDyn = Math.max(320, window.innerWidth || 1280);
      applyResponsiveFlexLayout(div, ui, vwDyn);
      const j = getUiArg(ui, 'justify', 1);
      div.style.justifyContent = (j === 'sb' || j === 'space_between') ? 'space-between' : (j === 'sa' || j === 'space_around') ? 'space-around' : (j === 'c' || j === 'center') ? 'center' : (j === 'e' || j === 'end') ? 'flex-end' : 'flex-start';
      const al = getUiArg(ui, 'align', 2);
      div.style.alignItems = (al === 's' || al === 'start') ? 'flex-start' : (al === 'e' || al === 'end') ? 'flex-end' : (al === 'st' || al === 'stretch') ? 'stretch' : 'center';
      div.style.gap = (getUiArg(ui, 'gap', 3) ?? 8) + 'px';
      const pad = getResponsiveRaw(ui, 'pad_mobile', 'pad_tablet', 'pad_desktop', 'pad', vwDyn)?.value ?? getUiArg(ui, 'pad', null);
      const padX = getUiArg(ui, 'pad_x', null) ?? pad;
      const padY = getUiArg(ui, 'pad_y', null) ?? pad;
      div.style.padding = (padY !== undefined ? padY : 0) + 'px ' + (padX !== undefined ? padX : 0) + 'px';
      const bg = resolveColor(getUiArg(ui, 'bg', null), null, itemCtx);
      const bgEnd = resolveColor(getUiArg(ui, 'bg_end', null), null, itemCtx);
      if (bg && bgEnd) applySurfaceBg(div, bg, bgEnd, getUiArg(ui, 'grad_dir', null), itemCtx);
      else div.style.background = bg || 'transparent';
      div.style.borderRadius = (getUiArg(ui, 'r', null) ?? 0) + 'px';
      const bdr = resolveColor(getUiArg(ui, 'border', null), null, itemCtx);
      if (bdr) applyBorderStyle(div, bdr, getUiArg(ui, 'border_w', null), itemCtx); else div.style.border = 'none';
      applyShadowStyle(div, getUiArg(ui, 'shadow', null));
      const growArg = getUiArg(ui, 'grow', null);
      if (growArg !== undefined && growArg !== null && Number(growArg) > 0) {
        div.style.flexGrow = String(Number(growArg));
        div.style.flexShrink = '1';
        div.style.minWidth = '0';
      }
      const wArg = getUiNamedRaw(ui, 'w');
      if (wArg) {
        if (wArg.arg_kind === 'percent') {
          div.style.width = wArg.value + '%';
          div.style.flexShrink = '0';
        } else if (typeof wArg.value === 'number') {
          div.style.width = wArg.value + 'px';
          if (wArg.value === 0 && Number(growArg) > 0) div.style.flexShrink = '1';
          else div.style.flexShrink = '0';
        }
      }
      const hArg = getUiNamedRaw(ui, 'h');
      if (hArg) {
        if (hArg.arg_kind === 'percent') div.style.minHeight = hArg.value + '%';
        else if (typeof hArg.value === 'number') div.style.minHeight = hArg.value + 'px';
      }
      for (const ch of (ui.body?.body_kind === 'children' ? ui.body.value : [])) {
        const c = renderDynamicNode(ch, nodeMap, itemCtx);
        if (c) div.appendChild(c);
      }
      if ((ui.events || []).some(ev => ev.event === 'tap')) {
        div.style.cursor = 'pointer';
        div.addEventListener('click', e => {
          e.stopPropagation();
          runNodeEvent(ui, 'tap', itemCtx);
        });
      }
      if ((ui.events || []).some(ev => ev.event === 'context')) {
        div.addEventListener('contextmenu', e => {
          e.preventDefault();
          e.stopPropagation();
          runNodeEvent(ui, 'context', itemCtx);
        });
      }
      return applyTooltip(div, ui, itemCtx);
    }

    let lastRenderW = window.innerWidth;
    let lastRenderH = window.innerHeight;
    let pendingResizeRender = false;
    function isFormControlFocused() {
      return ['INPUT', 'TEXTAREA', 'SELECT'].includes(document.activeElement?.tagName);
    }
    function handleViewportResize() {
      if (isFormControlFocused()) {
        pendingResizeRender = true;
        return;
      }
      pendingResizeRender = false;
      renderStage();
    }
    function handleFocusOutAfterResize() {
      if (!pendingResizeRender) return;
      setTimeout(() => {
        if (!pendingResizeRender || isFormControlFocused()) return;
        pendingResizeRender = false;
        if (window.innerWidth !== lastRenderW || window.innerHeight !== lastRenderH) {
          renderStage();
        }
      }, 250);
    }

    // --- Hito 25: Incremental DOM Reconciler & Signal Subscription Graph ---
    const mountedNodes = new Map();
    const mountedMeta = new Map();
    const signalSubscribers = new Map();
    const nodeDependencies = new Map();
    const dirtySignals = new Set();
    const lastSignalSnapshot = new Map();
    const canvasObservers = new Map();
    let mountedProgramRef = null;
    let mountedViewportKey = "";
    let depGraphProgramRef = null;
    let aionLastRenderedRouters = Object.create(null);
    let aionLastFlowContainers = new Set();
    let aionLastScrollContainers = new Set();

    function aionCollectSigRefs(val, out) {
      if (val === null || val === undefined) return;
      if (typeof val === "string") {
        if (!val.includes("#S") && !val.includes("#C")) return;
        const re = /#(?:S|C)[A-Za-z0-9_]*/g;
        let m;
        while ((m = re.exec(val)) !== null) {
          const id = m[0];
          if (id.startsWith("#CFG") || id.startsWith("#CMP")) continue;
          if (typeof programNodeMap !== "undefined" && Object.keys(programNodeMap).length > 0 && !(id in programNodeMap)) continue;
          out.add(id);
        }
        return;
      }
      if (Array.isArray(val)) {
        for (let i = 0; i < val.length; i++) aionCollectSigRefs(val[i], out);
        return;
      }
      if (typeof val === "object") {
        if (val.expr_kind === "node_ref" && typeof val.value === "string") {
          const id = val.value;
          if ((id.startsWith("#S") || id.startsWith("#C")) && !id.startsWith("#CFG") && !id.startsWith("#CMP")) out.add(id);
          return;
        }
        if (val.arg_kind === "node_ref" && typeof val.value === "string") {
          const id = val.value;
          if ((id.startsWith("#S") || id.startsWith("#C")) && !id.startsWith("#CFG") && !id.startsWith("#CMP")) out.add(id);
          return;
        }
        const vals = Object.values(val);
        for (let i = 0; i < vals.length; i++) aionCollectSigRefs(vals[i], out);
      }
    }

    function ensureNodeDependencyGraph() {
      const prog = bundle?.program;
      if (!prog || !Array.isArray(prog.nodes)) return false;
      if (depGraphProgramRef === prog) return true;
      depGraphProgramRef = prog;
      signalSubscribers.clear();
      nodeDependencies.clear();
      if (typeof ensureComputedGraph === "function") ensureComputedGraph();

      const compDepsCache = new Map();
      const expandComputed = (sigId, targetSet, seen) => {
        if (seen.has(sigId)) return;
        seen.add(sigId);
        targetSet.add(sigId);
        if (sigId.startsWith("#C") && typeof computedGraph !== "undefined") {
          const cNode = computedGraph.byId.get(sigId);
          if (cNode?.kind?.expr) {
            let direct = compDepsCache.get(sigId);
            if (!direct) {
              direct = new Set();
              aionCollectSigRefs(cNode.kind.expr, direct);
              compDepsCache.set(sigId, direct);
            }
            for (const d of direct) expandComputed(d, targetSet, seen);
          }
        }
      };

      for (const n of prog.nodes) {
        const ui = n.kind;
        if (ui?.node_type !== "ui") continue;
        const rawRefs = new Set();
        if (ui.body) aionCollectSigRefs(ui.body, rawRefs);
        if (ui.args) aionCollectSigRefs(ui.args, rawRefs);
        const expanded = new Set();
        const seen = new Set();
        for (const r of rawRefs) expandComputed(r, expanded, seen);
        if (expanded.size > 0) {
          nodeDependencies.set(n.id, expanded);
          for (const sigId of expanded) {
            let subs = signalSubscribers.get(sigId);
            if (!subs) {
              subs = new Set();
              signalSubscribers.set(sigId, subs);
            }
            subs.add(n.id);
          }
        }
      }
      return true;
    }

    function markSignalDirtyForReconcile(sigId) {
      if (!sigId) return;
      dirtySignals.add(sigId);
      if (typeof computedGraph !== "undefined" && computedGraph.revDeps.has(sigId)) {
        const stack = [sigId];
        const seen = new Set([sigId]);
        while (stack.length > 0) {
          const cur = stack.pop();
          const deps = computedGraph.revDeps.get(cur);
          if (!deps) continue;
          for (const cid of deps) {
            if (seen.has(cid)) continue;
            seen.add(cid);
            dirtySignals.add(cid);
            stack.push(cid);
          }
        }
      }
    }

    function aionSnapshotSignals() {
      const cur = typeof currentSignals === "function" ? currentSignals() : signals;
      lastSignalSnapshot.clear();
      for (const k of Object.keys(cur)) {
        lastSignalSnapshot.set(k, cur[k]);
      }
    }

    function aionCollectDirtySignals() {
      const cur = typeof currentSignals === "function" ? currentSignals() : signals;
      const out = new Set(dirtySignals);
      for (const k of Object.keys(cur)) {
        if (!lastSignalSnapshot.has(k) || lastSignalSnapshot.get(k) !== cur[k]) {
          out.add(k);
        }
      }
      for (const k of lastSignalSnapshot.keys()) {
        if (!(k in cur)) out.add(k);
      }
      dirtySignals.clear();
      if (out.size > 0 && typeof computedGraph !== "undefined") {
        const stack = Array.from(out);
        while (stack.length > 0) {
          const s = stack.pop();
          const deps = computedGraph.revDeps.get(s);
          if (!deps) continue;
          for (const cid of deps) {
            if (!out.has(cid)) {
              out.add(cid);
              stack.push(cid);
            }
          }
        }
      }
      return out;
    }

    function aionDisposeCanvasObserver(id) {
      const ro = canvasObservers.get(id);
      if (ro) {
        try { ro.disconnect(); } catch (_) {}
        canvasObservers.delete(id);
      }
    }

    function aionDisposeSubtree(id, nodeMap) {
      aionDisposeCanvasObserver(id);
      const prevListCtrl = activeListControllers.get(id);
      if (prevListCtrl && typeof prevListCtrl.dispose === 'function') prevListCtrl.dispose();
      activeListControllers.delete(id);
      const el = mountedNodes.get(id);
      if (el && typeof el.remove === "function") el.remove();
      mountedNodes.delete(id);
      const prevMeta = mountedMeta.get(id);
      mountedMeta.set(id, { visible: false, widget: nodeMap?.[id]?.widget || prevMeta?.widget || null, parent: prevMeta?.parent || null });
      const ui = nodeMap?.[id];
      if (ui?.body?.body_kind === "children" && Array.isArray(ui.body.value)) {
        for (const cid of ui.body.value) {
          if (mountedNodes.has(cid)) aionDisposeSubtree(cid, nodeMap);
        }
      }
    }

    function aionDrawCanvas(el, ui, cssW, cssH) {
      if (!el || !ui) return;
      const bgHex = resolveColor(getUiArg(ui, "bg", 2), "#0F172A");
      const cmdSig = getUiArg(ui, "bind", 3);
      const cmds = Array.isArray(sigVal(cmdSig)) ? sigVal(cmdSig) : [];
      const w = Math.max(1, Math.round(cssW || 0));
      const h = Math.max(1, Math.round(cssH || 0));
      const dpr = (typeof window !== "undefined" && window.devicePixelRatio) || 1;
      const targetW = Math.max(1, Math.round(w * dpr));
      const targetH = Math.max(1, Math.round(h * dpr));
      if (el.width !== targetW) el.width = targetW;
      if (el.height !== targetH) el.height = targetH;
      const ctx = el.getContext ? el.getContext("2d") : null;
      if (!ctx) return;
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.fillStyle = bgHex;
      ctx.fillRect(0, 0, w, h);
      for (const c of cmds) {
        if (!c || typeof c !== "object") continue;
        const op = c.op;
        ctx.save();
        ctx.lineCap = "round";
        ctx.lineJoin = "round";
        if (op === "rect") {
          const r = Number(c.r) || 0;
          ctx.beginPath();
          if (r > 0 && ctx.roundRect) ctx.roundRect(Number(c.x)||0, Number(c.y)||0, Number(c.w)||0, Number(c.h)||0, r);
          else ctx.rect(Number(c.x)||0, Number(c.y)||0, Number(c.w)||0, Number(c.h)||0);
          if (c.fill) { ctx.fillStyle = c.fill; ctx.fill(); }
          if (c.stroke) { ctx.strokeStyle = c.stroke; ctx.lineWidth = Number(c.sw)||2; ctx.stroke(); }
        } else if (op === "circle") {
          ctx.beginPath();
          ctx.arc(Number(c.cx)||0, Number(c.cy)||0, Math.max(0, Number(c.r)||0), 0, Math.PI * 2);
          if (c.fill) { ctx.fillStyle = c.fill; ctx.fill(); }
          if (c.stroke) { ctx.strokeStyle = c.stroke; ctx.lineWidth = Number(c.sw)||2; ctx.stroke(); }
        } else if (op === "arc") {
          const st = ((Number(c.start)||0) * Math.PI) / 180;
          const sw = ((Number(c.sweep)||90) * Math.PI) / 180;
          ctx.beginPath();
          ctx.arc(Number(c.cx)||0, Number(c.cy)||0, Math.max(0, Number(c.r)||0), st, st + sw, sw < 0);
          ctx.strokeStyle = c.stroke || "#2563EB";
          ctx.lineWidth = Number(c.sw)||2;
          ctx.stroke();
        } else if (op === "line") {
          ctx.beginPath();
          ctx.moveTo(Number(c.x1)||0, Number(c.y1)||0);
          ctx.lineTo(Number(c.x2)||0, Number(c.y2)||0);
          ctx.strokeStyle = c.stroke || "#FFFFFF";
          ctx.lineWidth = Number(c.sw)||2;
          ctx.stroke();
        } else if (op === "path" && c.d) {
          const p2d = new Path2D(String(c.d));
          if (c.fill) { ctx.fillStyle = c.fill; ctx.fill(p2d); }
          if (c.stroke) { ctx.strokeStyle = c.stroke; ctx.lineWidth = Number(c.sw)||2; ctx.stroke(p2d); }
        } else if (op === "text") {
          ctx.font = (Number(c.size)||14) + "px -apple-system, BlinkMacSystemFont, sans-serif";
          ctx.fillStyle = c.color || "#FFFFFF";
          ctx.fillText(String(c.text ?? ""), Number(c.x)||0, Number(c.y)||0);
        } else if (op === "pixel") {
          const sz = Math.max(1, Number(c.size)||1);
          ctx.fillStyle = c.color || "#FFFFFF";
          ctx.fillRect(Number(c.x)||0, Number(c.y)||0, sz, sz);
        } else if (op === "pixels" && Array.isArray(c.pts)) {
          const sz = Math.max(1, Number(c.size)||1);
          for (const pt of c.pts) {
            if (Array.isArray(pt)) {
              ctx.fillStyle = pt[2] || c.color || "#FFFFFF";
              ctx.fillRect(Number(pt[0])||0, Number(pt[1])||0, sz, sz);
            } else if (pt && typeof pt === "object") {
              ctx.fillStyle = pt.color || c.color || "#FFFFFF";
              ctx.fillRect(Number(pt.x)||0, Number(pt.y)||0, sz, sz);
            }
          }
        }
        ctx.restore();
      }
    }

    function aionAttachCanvasObserver(id, el, ui, fallbackW, fallbackH) {
      aionDisposeCanvasObserver(id);
      if (typeof ResizeObserver !== "function") return;
      try {
        const ro = new ResizeObserver((entries) => {
          for (const entry of entries) {
            const cr = entry.contentRect;
            if (cr && cr.width > 0 && cr.height > 0) {
              aionDrawCanvas(el, ui, cr.width, cr.height);
            } else {
              aionDrawCanvas(el, ui, fallbackW, fallbackH);
            }
          }
        });
        ro.observe(el);
        canvasObservers.set(id, ro);
      } catch (_) {}
    }

    function aionPatchNodeInPlace(id, ui, el, layout, itemCtx) {
      if (!ui || !el) return false;
      const curSigs = typeof currentSignals === "function" ? currentSignals() : signals;
      if (ui.widget === "TXT") {
        if (el.dataset?.template !== undefined) {
          const nextText = resolveText(el.dataset.template, null);
          if (el.textContent !== nextText) el.textContent = nextText;
        }
        const nextCol = resolveColor(getUiArg(ui, "color", 2), "#0F172A");
        if (el.style.color !== nextCol) el.style.color = nextCol;
        return true;
      }
      if (ui.widget === "BTN") {
        const isDisabled = applyBtnStyle(el, ui);
        el._aionDisabled = isDisabled;
        return true;
      }
      if (ui.widget === "INP") {
        if (typeof el._aionDateUpdate === "function") {
          el._aionDateUpdate();
          return true;
        }
        const boundSig = getUiArg(ui, "bind", 4);
        const inpEl = (el.tagName === "INPUT" || el.tagName === "TEXTAREA") ? el : (el.children && el.children[0]);
        if (inpEl) {
          const isDisabled = resolveBoolProp(getUiArg(ui, "disabled", null), null);
          inpEl.disabled = isDisabled;
          const bg = resolveColor(getUiArg(ui, "bg", 3), null);
          if (bg) inpEl.style.background = bg;
          const col = resolveColor(getUiArg(ui, "color", null), null);
          if (col) inpEl.style.color = col;
          const bd = getUiArg(ui, "border", null);
          if (bd !== undefined && bd !== null) applyBorderStyle(inpEl, bd);
          if (boundSig) {
            const inpType = String(getUiArg(ui, "type", null) || "text").toLowerCase();
            if (inpType === "date") {
              const fmt = aionResolveStrProp(getUiArg(ui, "format", null)) || "YYYY-MM-DD";
              const rawSig = curSigs[boundSig] ?? "";
              const parts = aionParseDateFlexible(rawSig, fmt);
              const nextIso = parts ? aionFormatDateParts(parts.y, parts.m, parts.d, "YYYY-MM-DD") : "";
              if (document.activeElement !== inpEl && inpEl.value !== nextIso) inpEl.value = nextIso;
              const minRaw = getUiArg(ui, "min", null);
              const maxRaw = getUiArg(ui, "max", null);
              if (minRaw !== undefined && minRaw !== null) {
                const mp = aionParseDateFlexible(aionResolveStrProp(minRaw), fmt);
                inpEl.min = mp ? aionFormatDateParts(mp.y, mp.m, mp.d, "YYYY-MM-DD") : "";
              }
              if (maxRaw !== undefined && maxRaw !== null) {
                const xp = aionParseDateFlexible(aionResolveStrProp(maxRaw), fmt);
                inpEl.max = xp ? aionFormatDateParts(xp.y, xp.m, xp.d, "YYYY-MM-DD") : "";
              }
              const themeNode = themeNodeCache || (bundle?.program?.nodes || []).find(n => n.kind?.node_type === 'theme')?.kind;
              const isDark = Boolean(themeNode && themeNode.mode_signal && truthy(sigVal(themeNode.mode_signal)));
              inpEl.style.colorScheme = isDark ? 'dark' : 'light';
            } else {
              const nextVal = String(curSigs[boundSig] ?? "");
              if (document.activeElement !== inpEl && inpEl.value !== nextVal) {
                inpEl.value = nextVal;
              }
            }
          }
        }
        const floatLabel = getUiArg(ui, "label", null);
        if (floatLabel && el.children && el.children[1]) {
          const nextLbl = resolveText(String(floatLabel), null);
          if (el.children[1].textContent !== nextLbl) el.children[1].textContent = nextLbl;
        }
        return true;
      }
      if (ui.widget === "SEL" || ui.widget === "SELECT") {
        const boundSig = getUiArg(ui, "bind", 4);
        const curVal = boundSig ? String(curSigs[boundSig] ?? "") : "";
        if (el.tagName === "SELECT") {
          if (el.value !== curVal) el.value = curVal;
          const opts = extractSelectOptions(ui);
          if (Array.isArray(el.children) && el.children.length === opts.length) {
            for (let i = 0; i < opts.length; i++) {
              const txt = resolveText(opts[i].label, null);
              if (el.children[i].textContent !== txt) el.children[i].textContent = txt;
              el.children[i].selected = opts[i].value === curVal;
            }
          } else {
            return false;
          }
        } else {
          const opts = extractSelectOptions(ui);
          const matched = opts.find(o => o.value === curVal);
          const isSearchable = getUiArg(ui, "searchable", null) === true;
          const explicitPh = getUiArg(ui, "placeholder", null) || (ui.body?.body_kind === "text" ? (ui.body.value?.template || "") : "");
          const ph = explicitPh || (isSearchable ? aionT('search_placeholder') : "");
          const hasValue = Boolean(matched || curVal);
          const isPlaceholder = !hasValue && Boolean(ph);
          const nextLbl = matched ? resolveText(matched.label, null) : (curVal || ph || (!isSearchable && opts[0] ? resolveText(opts[0].label, null) : ""));
          const lblEl = el.children && el.children[0];
          if (lblEl) {
            if (lblEl.textContent !== nextLbl) lblEl.textContent = nextLbl;
            if (isPlaceholder) {
              lblEl.style.color = resolveThemeTokenColor('text_muted') || '#64748B';
            } else {
              lblEl.style.color = resolveColor(getUiArg(ui, 'color', null), null) || resolveThemeTokenColor('text') || '#0F172A';
            }
          }
        }
        return true;
      }
      if (ui.widget === "SW" || ui.widget === "SWITCH") {
        const boundSig = getUiArg(ui, "bind", 4);
        const offBg = resolveColor(getUiArg(ui, "off", 2), "#CBD5E1");
        const onBg = resolveColor(getUiArg(ui, "on", 3), "#2563EB");
        const isOn = boundSig ? truthy(sigVal(boundSig)) : false;
        el.setAttribute("aria-checked", String(isOn));
        el.style.background = isOn ? onBg : offBg;
        el.style.justifyContent = isOn ? "flex-end" : "flex-start";
        return true;
      }
      if (ui.widget === "PROG") {
        const fill = el.children && el.children[0];
        if (fill) {
          fill.style.width = clampPct(sigVal(getUiArg(ui, "bind", 5))) + "%";
          fill.style.background = resolveColor(getUiArg(ui, "fill", 4), "#2563EB");
        }
        return true;
      }
      if (ui.widget === "RING") {
        const thick = getUiArg(ui, "thickness", 1) ?? 10;
        const track = resolveColor(getUiArg(ui, "track", 2), "#E2E8F0");
        const fillC = resolveColor(getUiArg(ui, "fill", 3) ?? getUiArg(ui, "color", null), "#2563EB");
        const bindArg = getUiArg(ui, "bind", 4);
        const pct = clampPct((bindArg && typeof bindArg === "object" && bindArg.kind) ? evalExpr(bindArg, null, null) : sigVal(bindArg));
        const arc = el.children && el.children[0];
        if (arc) {
          arc.style.background = "conic-gradient(" + fillC + " " + (pct * 3.6) + "deg, " + track + " 0)";
          const mask = "radial-gradient(farthest-side, transparent calc(100% - " + thick + "px), #000 calc(100% - " + thick + "px))";
          arc.style.webkitMask = mask;
          arc.style.mask = mask;
        }
        const lblRaw = getUiArg(ui, "label", null);
        if (lblRaw !== undefined && lblRaw !== null && lblRaw !== "" && el.children && el.children[1]) {
          const lblTxt = (typeof lblRaw === "object" && lblRaw.kind)
            ? String(evalExpr(lblRaw, null, null) ?? "")
            : resolveText(String(lblRaw));
          if (el.children[1].textContent !== lblTxt) el.children[1].textContent = lblTxt;
        }
        return true;
      }
      if (ui.widget === "IMG") {
        if (ui.body?.body_kind === "text") {
          const nextSrc = resolveText(ui.body.value.template, itemCtx || null).trim();
          if (!nextSrc) {
            el.removeAttribute("src");
            el.style.display = "none";
          } else {
            el.style.display = "";
            el.onerror = () => { el.style.display = "none"; };
            if (el.src !== nextSrc) el.src = nextSrc;
          }
        }
        return true;
      }
      if (ui.widget === "ICON") {
        const color = resolveColor(getUiArg(ui, "color", 1), "#0F172A");
        const name = ui.body?.body_kind === "text" ? resolveText(ui.body.value.template, null).trim() : "";
        const d = (bundle.icons && bundle.icons[name]) || "";
        const svg = el.children && el.children[0];
        if (svg) {
          svg.setAttribute("stroke", color);
          if (svg.children && svg.children[0]) svg.children[0].setAttribute("d", d);
        }
        return true;
      }
      if (ui.widget === "CANVAS") {
        const bx = layout?.boxes?.[id];
        const rect = typeof el.getBoundingClientRect === "function" ? el.getBoundingClientRect() : null;
        const cw = (rect && rect.width > 0) ? rect.width : (bx?.width || 320);
        const ch = (rect && rect.height > 0) ? rect.height : (bx?.height || 240);
        aionDrawCanvas(el, ui, cw, ch);
        return true;
      }
      if (ui.widget === "LIST") {
        const ctrl = activeListControllers.get(id);
        if (ctrl) {
          const nextItems = Array.isArray(curSigs[ctrl.listSig]) ? curSigs[ctrl.listSig] : [];
          ctrl.updateItems(nextItems);
          return true;
        }
        return false;
      }
      if (ui.widget === "FLEX" || ui.widget === "ROOT" || ui.widget === "NAV" || ui.widget === "MODAL") {
        if (ui.widget === "FLEX") {
          const fBg = resolveColor(getUiArg(ui, "bg", null), null);
          const fBgEnd = resolveColor(getUiArg(ui, "bg_end", null), null);
          const fGradDir = getUiArg(ui, "grad_dir", null);
          if (fBg || fBgEnd) applySurfaceBg(el, fBg, fBgEnd, fGradDir);
          const fBorder = getUiArg(ui, "border", null);
          if (fBorder) applyBorderStyle(el, fBorder, getUiArg(ui, "border_w", null));
          applyShadowStyle(el, getUiArg(ui, "shadow", null));
        } else if (ui.widget === "ROOT") {
          const rootBg = resolveColor(getUiArg(ui, "bg", 4), null);
          if (rootBg) el.style.background = rootBg;
        } else if (ui.widget === "NAV") {
          const navBg = resolveColor(getUiArg(ui, "bg", 2), null);
          if (navBg) el.style.background = navBg;
        }
        return true;
      }
      // Charts or custom widgets fall back to remount for that node/subtree
      return false;
    }

    function aionRoutersChanged() {
      const keys = Object.keys(activeScreens);
      const prevKeys = Object.keys(aionLastRenderedRouters);
      if (keys.length !== prevKeys.length) return true;
      for (const k of keys) {
        if (activeScreens[k] !== aionLastRenderedRouters[k]) return true;
      }
      return false;
    }

    function aionClearMounted() {
      for (const ro of canvasObservers.values()) {
        try { ro.disconnect(); } catch (_) {}
      }
      canvasObservers.clear();
      mountedNodes.clear();
      mountedMeta.clear();
      for (const ctrl of activeListControllers.values()) {
        if (ctrl && typeof ctrl.dispose === 'function') ctrl.dispose();
      }
      activeListControllers.clear();
    }

    function aionViewportBucket(vw) {
      if (vw < 600) return "mobile";
      if (vw <= 1100) return "tablet";
      return "desktop";
    }

    function renderStage(forceRemount) {
      if (typeof recomputeComputedSignals === 'function') recomputeComputedSignals();
      syncThemeCssVars();
      if (window.__aionTicking && isFormControlFocused()) {
        refreshReactiveUI();
        return;
      }
      ensureNodeDependencyGraph();
      lastRenderW = window.innerWidth;
      lastRenderH = window.innerHeight;
      pendingResizeRender = false;
      const stage = document.getElementById('stage');
      const vw = Math.max(320, window.innerWidth);
      const vh = Math.max(480, window.innerHeight);
      const isDesktop = vw >= 900;
      const vpKey = aionViewportBucket(vw);
      const layout = aionResolveLayout(vw, vh, isDesktop);
      const vp = layout.viewport;

      const nodeMap = Object.keys(programNodeMap).length > 0 ? programNodeMap : (() => {
        const m = Object.create(null);
        for (const n of bundle.program.nodes) {
          if (n.kind?.node_type === 'ui') indexUiNode(n.kind);
          m[n.id] = n.kind;
        }
        return m;
      })();
      const parentMap = Object.create(null);
      for (const [id, b] of Object.entries(layout.boxes)) {
        if (b.parent) parentMap[id] = b.parent;
      }
      initRouters();

      const canReconcile = !forceRemount
        && mountedNodes.size > 0
        && mountedProgramRef === bundle.program
        && mountedViewportKey === vpKey
        && !aionRoutersChanged()
        && (!stage.children || stage.children.length > 0);

      const elMap = {};
      const postMountHooks = [];
      const scrollContainers = canReconcile ? new Set(aionLastScrollContainers) : new Set();
      const flowContainers = canReconcile ? new Set(aionLastFlowContainers) : new Set();
      const hasDynListOrRouter = Object.create(null);
      const needsFlowSubtree = Object.create(null);
      const prevOpenModals = openModalIds;
      const nextOpenModals = canReconcile ? new Set(openModalIds) : new Set();

      function scanFlowFlags(nid) {
        if (nid in hasDynListOrRouter) return;
        hasDynListOrRouter[nid] = false;
        needsFlowSubtree[nid] = false;
        const u = nodeMap[nid];
        if (!u || u.node_type !== 'ui') return;
        if (u.widget === 'ROUTER' || (u.widget === 'LIST' && getDynamicListSig(u))) {
          hasDynListOrRouter[nid] = true;
        }
        if ((u.widget === 'TXT' && hasUiFlag(u, 'wrap')) || (u.widget === 'FLEX' && hasUiFlag(u, 'wrap'))) {
          needsFlowSubtree[nid] = true;
        }
        if (u.body?.body_kind === 'children') {
          for (const cid of u.body.value) {
            if (!layout.boxes[cid]) continue;
            scanFlowFlags(cid);
            if (hasDynListOrRouter[cid]) hasDynListOrRouter[nid] = true;
            if (needsFlowSubtree[cid]) needsFlowSubtree[nid] = true;
          }
        }
      }
      if (!canReconcile) for (const fid of layout.paint_order) {
        const u = nodeMap[fid];
        if (!u || u.node_type !== 'ui') continue;
        if (u.widget === 'ROOT' || u.widget === 'FLEX' || u.widget === 'NAV' || u.widget === 'ROUTER' || u.widget === 'MODAL') {
          flowContainers.add(fid);
        }
        if (u.widget === 'MODAL') continue;
        scanFlowFlags(fid);
      }
      function applyFlowContainerStyle(el, u) {
        if (u.widget === 'MODAL') {
          const mSheet = getUiArg(u, 'sheet', null) || 'center';
          el.style.display = 'flex';
          if (mSheet === 'bottom') {
            el.style.flexDirection = 'column';
            el.style.justifyContent = 'flex-end';
            el.style.alignItems = 'center';
          } else if (mSheet === 'right') {
            el.style.flexDirection = 'row';
            el.style.justifyContent = 'flex-end';
            el.style.alignItems = 'stretch';
          } else {
            el.style.flexDirection = 'column';
            el.style.justifyContent = 'center';
            el.style.alignItems = 'center';
          }
          return;
        }
        if (u.widget === 'FLEX') {
          el.style.boxSizing = 'border-box';
          applyResponsiveFlexLayout(el, u, vw);
          const j = getUiArg(u, 'justify', 1);
          el.style.justifyContent = (j === 'c' || j === 'center') ? 'center'
            : (j === 'e' || j === 'end') ? 'flex-end'
            : (j === 'sb' || j === 'space_between') ? 'space-between'
            : (j === 'sa' || j === 'space_around') ? 'space-around'
            : 'flex-start';
          const al = getUiArg(u, 'align', 2);
          el.style.alignItems = (al === 'c' || al === 'center') ? 'center'
            : (al === 'e' || al === 'end') ? 'flex-end'
            : (al === 'st' || al === 'stretch') ? 'stretch'
            : 'flex-start';
          const gapPx = Number(getUiArg(u, 'gap', 3) ?? 0) || 0;
          el.style.gap = gapPx + 'px';
          const padAll = Number(getResponsiveRaw(u, 'pad_mobile', 'pad_tablet', 'pad_desktop', 'pad', vw)?.value ?? getUiArg(u, 'pad', null) ?? 0) || 0;
          const padX = Number(getUiArg(u, 'pad_x', null) ?? padAll) || 0;
          const padY = Number(getUiArg(u, 'pad_y', null) ?? padAll) || 0;
          el.style.padding = padY + 'px ' + padX + 'px';
          return;
        }
        if (u.widget === 'ROOT') {
          el.style.display = 'flex';
          el.style.flexDirection = 'column';
          el.style.width = '100%';
          el.style.height = '100%';
          el.style.minWidth = '0';
          el.style.minHeight = '0';
          el.style.flex = '1 1 auto';
          el.style.boxSizing = 'border-box';
          const padAll = Number(getResponsiveRaw(u, 'pad_mobile', 'pad_tablet', 'pad_desktop', 'pad', vw)?.value ?? getUiArg(u, 'pad', null) ?? 0) || 0;
          const padX = Number(getUiArg(u, 'pad_x', 0) ?? padAll) || 0;
          const padY = Number(getUiArg(u, 'pad_y', 1) ?? padAll) || 0;
          el.style.padding = padY + 'px ' + padX + 'px';
          return;
        }
        if (u.widget === 'ROUTER') {
          el.style.display = 'flex';
          el.style.flexDirection = 'column';
          el.style.width = '100%';
          el.style.height = '100%';
          el.style.minWidth = '0';
          el.style.minHeight = '0';
          el.style.flex = '1 1 auto';
          el.style.boxSizing = 'border-box';
          return;
        }
        if (u.widget === 'NAV') {
          el.style.display = 'flex';
          el.style.flexDirection = 'row';
          el.style.justifyContent = 'space-around';
          el.style.alignItems = 'center';
          el.style.width = '100%';
          el.style.boxSizing = 'border-box';
          el.style.flexShrink = '0';
        }
      }
      function findScrollAncestor(id) {
        let cur = parentMap[id];
        while (cur) {
          if (scrollContainers.has(cur) && elMap[cur]) return cur;
          cur = parentMap[cur];
        }
        return null;
      }


      function mountSingleNode(id, insertOrdered, itemCtx) {
        const box = layout.boxes[id];
        const ui = nodeMap[id];
        if (!box || !ui || ui.node_type !== 'ui') return false;
        if (!isNodeVisible(id, nodeMap, parentMap)) return false;

        let el;
        if (ui.widget === 'BTN') {
          el = document.createElement('button');
          el.className = 'aion-node aion-btn';
          el.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 6) + 'px';
          const isDisabled = applyBtnStyle(el, ui);
          el._aionDisabled = isDisabled;
          el.onclick = () => { if (!el._aionDisabled) handleNodeClick(ui); };
        } else if (ui.widget === 'INP') {
          const isMultiline = hasUiFlag(ui, 'multiline');
          const inpType = isMultiline ? 'text' : String(getUiArg(ui, 'type', null) || 'text').toLowerCase();
          const pickerMode = String(getUiArg(ui, 'picker_mode', null) || 'calendar').toLowerCase();
          const floatLabel = getUiArg(ui, 'label', null);
          const focusBorder = resolveColor(getUiArg(ui, 'focus_border', null), null);
          const boundSig = getUiArg(ui, 'bind', 4);
          const bg = resolveColor(getUiArg(ui, 'bg', 3), '#FFFFFF');
          const radius = getUiArg(ui, 'r', 2) ?? 6;
          const inpColor = resolveColor(getUiArg(ui, 'color', null), null);
          const phColor = resolveColor(getUiArg(ui, 'placeholder_color', null), null);
          const hasChangeEv = (ui.events || []).some(ev => ev.event === 'change');

          if (!isMultiline && inpType === 'date' && pickerMode !== 'native') {
            const fieldEl = document.createElement('div');
            fieldEl.className = 'aion-node aion-date-field';
            fieldEl.setAttribute('role', 'button');
            fieldEl.setAttribute('tabindex', '0');
            fieldEl.setAttribute('aria-haspopup', 'dialog');
            fieldEl.setAttribute('aria-expanded', 'false');
            fieldEl.style.borderRadius = radius + 'px';
            if (boundSig) fieldEl.dataset.aionId = id;

            const txtEl = document.createElement('span');
            txtEl.className = 'aion-date-text';
            const actWrap = document.createElement('span');
            actWrap.className = 'aion-date-actions';

            const clearBtn = document.createElement('button');
            clearBtn.type = 'button';
            clearBtn.className = 'aion-date-clear';
            clearBtn.setAttribute('aria-label', 'Clear date');
            clearBtn.textContent = '\u00D7';
            clearBtn.style.display = 'none';

            const calIcon = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
            calIcon.setAttribute('viewBox', '0 0 24 24');
            calIcon.setAttribute('width', '17');
            calIcon.setAttribute('height', '17');
            calIcon.setAttribute('fill', 'none');
            calIcon.setAttribute('stroke', 'currentColor');
            calIcon.setAttribute('stroke-width', '2');
            calIcon.setAttribute('stroke-linecap', 'round');
            calIcon.setAttribute('stroke-linejoin', 'round');
            calIcon.style.opacity = '0.72';
            calIcon.style.flexShrink = '0';
            calIcon.innerHTML = '<rect x="3" y="4" width="18" height="18" rx="2" ry="2"></rect><line x1="16" y1="2" x2="16" y2="6"></line><line x1="8" y1="2" x2="8" y2="6"></line><line x1="3" y1="10" x2="21" y2="10"></line>';

            actWrap.appendChild(clearBtn);
            actWrap.appendChild(calIcon);
            fieldEl.appendChild(txtEl);
            fieldEl.appendChild(actWrap);

            const placeholderTpl = ui.body?.body_kind === 'text' ? (ui.body.value.template || '') : '';

            const applyDateState = () => {
              const curBg = resolveColor(getUiArg(ui, 'bg', 3), '#FFFFFF');
              const curColor = resolveColor(getUiArg(ui, 'color', null), null) || resolveThemeTokenColor('text') || '#0F172A';
              const curPh = resolveColor(getUiArg(ui, 'placeholder_color', null), null) || resolveThemeTokenColor('text_muted') || '#94A3B8';
              const curFocus = resolveColor(getUiArg(ui, 'focus_border', null), null) || resolveThemeTokenColor('accent') || '#2563EB';
              fieldEl.style.background = curBg;
              applyBorderStyle(fieldEl, getUiArg(ui, 'border', null) || '#CBD5E1');
              applyShadowStyle(fieldEl, getUiArg(ui, 'shadow', null));
              fieldEl.style.setProperty('--aion-focus-border', curFocus);

              const isDisabled = resolveBoolProp(getUiArg(ui, 'disabled', null), null);
              fieldEl._aionDisabled = isDisabled;
              fieldEl.setAttribute('aria-disabled', isDisabled ? 'true' : 'false');
              fieldEl.setAttribute('tabindex', isDisabled ? '-1' : '0');

              const fmt = aionResolveStrProp(getUiArg(ui, 'format', null)) || 'YYYY-MM-DD';
              const dispFmt = aionResolveStrProp(getUiArg(ui, 'display_format', null)) || fmt;
              const rawVal = boundSig ? (signals[boundSig] ?? '') : '';
              const parts = aionParseDateFlexible(rawVal, fmt);
              const phText = resolveText(placeholderTpl, null) || (floatLabel ? resolveText(String(floatLabel), null) : '');

              if (parts) {
                txtEl.textContent = aionFormatDateParts(parts.y, parts.m, parts.d, dispFmt);
                txtEl.style.color = curColor;
                calIcon.style.color = curColor;
              } else {
                txtEl.textContent = phText || dispFmt;
                txtEl.style.color = curPh;
                calIcon.style.color = curPh;
              }

              const isClearable = resolveBoolProp(getUiArg(ui, 'clearable', null), null);
              clearBtn.style.display = (isClearable && Boolean(parts) && !isDisabled) ? 'inline-flex' : 'none';
              clearBtn.style.color = curPh;
            };

            const commitDate = async (parts) => {
              if (!boundSig) return;
              const fmt = aionResolveStrProp(getUiArg(ui, 'format', null)) || 'YYYY-MM-DD';
              const nextStr = parts ? aionFormatDateParts(parts.y, parts.m, parts.d, fmt) : '';
              setSignalSafe(boundSig, coerceVal(boundSig, nextStr));
              savePersisted();
              applyDateState();
              if (hasChangeEv) {
                await runNodeEvent(ui, 'change', null);
              } else {
                refreshReactiveUI();
              }
            };

            clearBtn.addEventListener('click', (e) => {
              e.stopPropagation();
              if (fieldEl._aionDisabled) return;
              commitDate(null);
            });

            const openPicker = () => {
              if (fieldEl._aionDisabled) return;
              const fmt = aionResolveStrProp(getUiArg(ui, 'format', null)) || 'YYYY-MM-DD';
              const locale = aionResolveStrProp(getUiArg(ui, 'locale', null)) || '';
              const firstDayRaw = getUiArg(ui, 'first_day', null);
              const firstDay = (firstDayRaw === 0 || firstDayRaw === 1) ? firstDayRaw : null;
              const rawVal = boundSig ? (signals[boundSig] ?? '') : '';
              const minRaw = getUiArg(ui, 'min', null);
              const maxRaw = getUiArg(ui, 'max', null);
              const minParts = (minRaw !== undefined && minRaw !== null) ? aionParseDateFlexible(aionResolveStrProp(minRaw), fmt) : null;
              const maxParts = (maxRaw !== undefined && maxRaw !== null) ? aionParseDateFlexible(aionResolveStrProp(maxRaw), fmt) : null;
              const isClearable = resolveBoolProp(getUiArg(ui, 'clearable', null), null);
              const phText = resolveText(placeholderTpl, null);
              const accent = resolveColor(getUiArg(ui, 'focus_border', null), null) || resolveThemeTokenColor('accent') || '#2563EB';
              fieldEl.setAttribute('aria-expanded', 'true');
              aionOpenDatePicker({
                valueParts: aionParseDateFlexible(rawVal, fmt),
                minParts,
                maxParts,
                locale,
                firstDay,
                clearable: isClearable,
                placeholder: phText,
                accentColor: accent,
                onSelect: (p) => commitDate(p),
                onClose: () => fieldEl.setAttribute('aria-expanded', 'false'),
              });
            };

            fieldEl.addEventListener('click', openPicker);
            fieldEl.addEventListener('keydown', (e) => {
              if (e.key === 'Enter' || e.key === ' ') {
                e.preventDefault();
                openPicker();
              }
            });

            fieldEl._aionDateUpdate = applyDateState;
            applyDateState();
            el = fieldEl;
          } else {
            const inpEl = document.createElement(isMultiline ? 'textarea' : 'input');
            inpEl.className = floatLabel ? 'aion-inp' : 'aion-node aion-inp';
            const dateFmt = (!isMultiline && inpType === 'date') ? (aionResolveStrProp(getUiArg(ui, 'format', null)) || 'YYYY-MM-DD') : 'YYYY-MM-DD';
            if (!isMultiline) {
              inpEl.type = inpType === 'datetime' ? 'datetime-local' : inpType;
              const minV = getUiArg(ui, 'min', null);
              const maxV = getUiArg(ui, 'max', null);
              const stepV = getUiArg(ui, 'step', null);
              if (inpType === 'date') {
                if (minV !== undefined && minV !== null) {
                  const mp = aionParseDateFlexible(aionResolveStrProp(minV), dateFmt);
                  if (mp) inpEl.min = aionFormatDateParts(mp.y, mp.m, mp.d, 'YYYY-MM-DD');
                }
                if (maxV !== undefined && maxV !== null) {
                  const xp = aionParseDateFlexible(aionResolveStrProp(maxV), dateFmt);
                  if (xp) inpEl.max = aionFormatDateParts(xp.y, xp.m, xp.d, 'YYYY-MM-DD');
                }
                const themeNode = themeNodeCache || (bundle?.program?.nodes || []).find(n => n.kind?.node_type === 'theme')?.kind;
                const isDark = Boolean(themeNode && themeNode.mode_signal && truthy(sigVal(themeNode.mode_signal)));
                inpEl.style.colorScheme = isDark ? 'dark' : 'light';
                inpEl.addEventListener('click', () => {
                  if (!inpEl.disabled && typeof inpEl.showPicker === 'function') {
                    try { inpEl.showPicker(); } catch (_) {}
                  }
                });
              } else {
                if (minV !== undefined && minV !== null) inpEl.min = String(minV);
                if (maxV !== undefined && maxV !== null) inpEl.max = String(maxV);
                if (stepV !== undefined && stepV !== null) inpEl.step = String(stepV);
              }
              if (inpType === 'range') {
                inpEl.style.accentColor = focusBorder || '#2563EB';
                inpEl.style.padding = '0';
                inpEl.style.cursor = 'pointer';
              }
            } else {
              inpEl.style.padding = '8px 12px';
              inpEl.style.resize = 'none';
            }
            inpEl.style.borderRadius = radius + 'px';
            inpEl.style.background = bg;
            if (inpColor) inpEl.style.color = inpColor;
            applyBorderStyle(inpEl, getUiArg(ui, 'border', null));
            applyShadowStyle(inpEl, getUiArg(ui, 'shadow', null));
            if (phColor) inpEl.style.setProperty('--aion-ph', phColor);
            if (focusBorder) inpEl.style.setProperty('--aion-focus-border', focusBorder);
            inpEl.disabled = resolveBoolProp(getUiArg(ui, 'disabled', null), null);
            if (floatLabel) inpEl.placeholder = ' ';
            else if (ui.body?.body_kind === 'text') inpEl.placeholder = ui.body.value.template;
            if (boundSig) {
              inpEl.dataset.aionId = id;
              if (!isMultiline && inpType === 'date') {
                const p = aionParseDateFlexible(signals[boundSig] ?? '', dateFmt);
                inpEl.value = p ? aionFormatDateParts(p.y, p.m, p.d, 'YYYY-MM-DD') : '';
              } else {
                inpEl.value = signals[boundSig] ?? '';
              }
              const debounceMs = Math.max(0, Number(getUiArg(ui, 'debounce_ms', null) ?? 0) || 0);
              let inpTimer = null;
              inpEl.addEventListener('input', e => {
                if (inpEl.disabled) return;
                let val = e.target.value;
                if (!isMultiline && inpType === 'date') {
                  if (!val) {
                    val = '';
                  } else {
                    const p = aionParseDateParts(val, 'YYYY-MM-DD');
                    val = p ? aionFormatDateParts(p.y, p.m, p.d, dateFmt) : val;
                  }
                }
                const applyInput = async () => {
                  setSignalSafe(boundSig, coerceVal(boundSig, val));
                  savePersisted();
                  if (hasChangeEv) {
                    await runNodeEvent(ui, 'change', null);
                  } else {
                    refreshReactiveUI();
                  }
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
          }
          if ((ui.events || []).some(ev => ev.event.startsWith('key:'))) {
            el.addEventListener('keydown', async e => {
              const combo = eventToKeyCombo(e);
              if (!combo) return;
              const matching = (ui.events || []).filter(ev => ev.event.startsWith('key:') && normalizeKeyComboJs(ev.event.slice(4)) === combo);
              if (matching.length) {
                e.preventDefault();
                e.stopPropagation();
                for (const evName of new Set(matching.map(m => m.event))) {
                  await runNodeEvent(ui, evName, null);
                }
              }
            });
          }
        } else if (ui.widget === 'SEL' || ui.widget === 'SELECT') {
          const boundSig = getUiArg(ui, 'bind', 4);
          const radius = getUiArg(ui, 'r', 2) ?? 6;
          const bg = resolveColor(getUiArg(ui, 'bg', 3), null) || resolveThemeTokenColor('input_bg') || '#FFFFFF';
          const selColor = resolveColor(getUiArg(ui, 'color', null), null) || resolveThemeTokenColor('text') || '#0F172A';
          const selBorder = resolveColor(getUiArg(ui, 'border', null), null) || resolveThemeTokenColor('border') || '#CBD5E1';
          const isSearchable = getUiArg(ui, 'searchable', null) === true;
          const popBg = resolveColor(getUiArg(ui, 'pop_bg', null), null) || resolveThemeTokenColor('surface') || bg || '#FFFFFF';
          const popBorder = resolveColor(getUiArg(ui, 'pop_border', null), null) || selBorder || '#CBD5E1';
          const popInputBg = resolveThemeTokenColor('input_bg') || resolveThemeTokenColor('surface_alt') || bg || '#F8FAFC';
          const popText = selColor || resolveThemeTokenColor('text') || '#0F172A';
          const popMuted = resolveThemeTokenColor('text_muted') || '#64748B';
          const popHoverBg = resolveColor(getUiArg(ui, 'hover_bg', null), null) || resolveThemeTokenColor('pill_bg') || resolveThemeTokenColor('surface_alt') || '#F1F5F9';
          const popAccent = resolveColor(getUiArg(ui, 'active_color', null), null) || resolveThemeTokenColor('accent') || '#1D4ED8';
          const popActiveBg = resolveColor(getUiArg(ui, 'active_bg', null), null) || resolveThemeTokenColor('pill_bg') || `color-mix(in srgb, ${popAccent} 18%, transparent)`;
          const popFocus = resolveColor(getUiArg(ui, 'focus_border', null), null) || popAccent;
          const searchBindSig = getUiArg(ui, 'search_bind', null);
          const hasSearchEv = (ui.events || []).some(ev => ev.event === 'search');
          const searchDebounce = Math.max(0, Number(getUiArg(ui, 'debounce_ms', null) ?? 250));
          let opts = extractSelectOptions(ui);
          const curVal = boundSig ? String(signals[boundSig] ?? '') : '';
          el = document.createElement('button');
          el.type = 'button';
          el.className = 'aion-node aion-sel';
          el.setAttribute('aria-haspopup', 'listbox');
          el.setAttribute('aria-expanded', 'false');
          el.style.borderRadius = radius + 'px';
          el.style.background = bg;
          el.style.color = selColor;
          el.style.display = 'flex';
          el.style.alignItems = 'center';
          el.style.justifyContent = 'space-between';
          el.style.padding = '0 10px';
          el.style.cursor = 'pointer';
          el.style.textAlign = 'left';
          el.style.minWidth = '0';
          el.style.overflow = 'hidden';
          el.style.border = '1px solid ' + selBorder;
          el.style.setProperty('--aion-focus-border', popFocus);
          applyBorderStyle(el, getUiArg(ui, 'border', null));
          applyShadowStyle(el, getUiArg(ui, 'shadow', null));
          const explicitPh = getUiArg(ui, 'placeholder', null) || (ui.body?.body_kind === 'text' ? (ui.body.value?.template || '') : '');
          const placeholder = explicitPh || (isSearchable ? aionT('search_placeholder') : '');
          const matched = opts.find(o => o.value === curVal);
          const lblSpan = document.createElement('span');
          lblSpan.style.flex = '1 1 auto';
          lblSpan.style.minWidth = '0';
          lblSpan.style.overflow = 'hidden';
          lblSpan.style.textOverflow = 'ellipsis';
          lblSpan.style.whiteSpace = 'nowrap';
          const initialLbl = matched ? resolveText(matched.label, null) : (curVal || placeholder || (!isSearchable && opts[0] ? resolveText(opts[0].label, null) : ''));
          lblSpan.textContent = initialLbl;
          if (!matched && !curVal && placeholder) lblSpan.style.color = popMuted;
          const caret = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
          caret.setAttribute('viewBox', '0 0 24 24');
          caret.setAttribute('width', '14');
          caret.setAttribute('height', '14');
          caret.setAttribute('fill', 'none');
          caret.setAttribute('stroke', popMuted);
          caret.setAttribute('stroke-width', '2');
          caret.setAttribute('stroke-linecap', 'round');
          caret.setAttribute('stroke-linejoin', 'round');
          caret.setAttribute('aria-hidden', 'true');
          caret.style.marginLeft = '8px';
          caret.style.flexShrink = '0';
          const caretPath = document.createElementNS('http://www.w3.org/2000/svg', 'path');
          caretPath.setAttribute('d', 'M6 9l6 6 6-6');
          caret.appendChild(caretPath);
          el.appendChild(lblSpan);
          el.appendChild(caret);
          let closeCurrentPop = null;
          const openSelectPop = () => {
            if (el.disabled) return;
            if (closeCurrentPop) {
              closeCurrentPop();
              return;
            }
            document.querySelectorAll('.aion-search-pop').forEach(p => {
              if (typeof p._aionClose === 'function') p._aionClose();
              else p.remove();
            });
            opts = extractSelectOptions(ui);
            const liveCurVal = boundSig ? String(signals[boundSig] ?? '') : '';
            const rect = el.getBoundingClientRect();
            const pop = document.createElement('div');
            pop.className = 'aion-search-pop';
            const popW = isSearchable ? Math.max(rect.width, 240) : Math.max(rect.width, 140);
            pop.style.cssText = `position:fixed;z-index:99999;background:${popBg};color:${popText};border:1px solid ${popBorder};border-radius:10px;box-shadow:0 12px 32px rgba(0,0,0,.35);padding:${isSearchable ? '8px' : '4px'};display:flex;flex-direction:column;gap:${isSearchable ? '6px' : '2px'};box-sizing:border-box;`;
            pop.style.left = Math.max(8, Math.min(rect.left, window.innerWidth - popW - 8)) + 'px';
            pop.style.width = popW + 'px';
            const searchInp = isSearchable ? document.createElement('input') : null;
            if (searchInp) {
              searchInp.type = 'text';
              searchInp.className = 'aion-search-inp';
              searchInp.placeholder = placeholder;
              searchInp.style.cssText = `width:100%;box-sizing:border-box;padding:8px 10px;border:1px solid ${popBorder};border-radius:6px;font-size:13px;outline:none;color:${popText};background:${popInputBg};`;
              searchInp.style.setProperty('--aion-search-ph', popMuted);
              searchInp.style.setProperty('--aion-focus-border', popFocus);
            }
            const listBox = document.createElement('div');
            listBox.setAttribute('role', 'listbox');
            listBox.style.cssText = 'max-height:220px;overflow-y:auto;display:flex;flex-direction:column;gap:2px;';
            let debounceTimer = null;
            let searchSeq = 0;
            let renderedOpts = [];
            let renderedRows = [];
            let activeIdx = -1;
            const updateActiveRow = (nextIdx, scroll = true) => {
              if (renderedRows.length === 0) {
                activeIdx = -1;
                return;
              }
              const clamped = Math.max(0, Math.min(nextIdx, renderedRows.length - 1));
              if (activeIdx >= 0 && renderedRows[activeIdx]) {
                const prevOpt = renderedOpts[activeIdx];
                const prevSel = prevOpt && prevOpt.value === liveCurVal;
                renderedRows[activeIdx].style.background = prevSel ? popActiveBg : 'transparent';
              }
              activeIdx = clamped;
              const curRow = renderedRows[activeIdx];
              const curOpt = renderedOpts[activeIdx];
              if (curRow) {
                const isSel = curOpt && curOpt.value === liveCurVal;
                curRow.style.background = isSel ? popActiveBg : popHoverBg;
                if (scroll && typeof curRow.scrollIntoView === 'function') {
                  curRow.scrollIntoView({ block: 'nearest' });
                }
              }
            };
            const closePop = () => {
              if (debounceTimer) { clearTimeout(debounceTimer); debounceTimer = null; }
              searchSeq++;
              pop.remove();
              el.setAttribute('aria-expanded', 'false');
              document.removeEventListener('click', onDocClick);
              document.removeEventListener('keydown', onKeyDown);
              closeCurrentPop = null;
            };
            pop._aionClose = closePop;
            closeCurrentPop = closePop;
            const selectOption = async o => {
              closePop();
              if (boundSig) {
                setSignalSafe(boundSig, coerceVal(boundSig, o.value));
                recomputeComputedSignals();
                savePersisted();
              }
              await runNodeEvent(ui, 'change', null);
              await runNodeEvent(ui, 'tap', null);
              renderStage();
            };
            const onKeyDown = ke => {
              if (ke.key === 'Escape') {
                ke.preventDefault();
                ke.stopPropagation();
                closePop();
                el.focus();
              } else if (ke.key === 'ArrowDown') {
                ke.preventDefault();
                ke.stopPropagation();
                updateActiveRow(activeIdx < 0 ? 0 : activeIdx + 1);
              } else if (ke.key === 'ArrowUp') {
                ke.preventDefault();
                ke.stopPropagation();
                updateActiveRow(activeIdx < 0 ? Math.max(0, renderedRows.length - 1) : activeIdx - 1);
              } else if (ke.key === 'Enter') {
                if (activeIdx >= 0 && renderedOpts[activeIdx]) {
                  ke.preventDefault();
                  ke.stopPropagation();
                  selectOption(renderedOpts[activeIdx]);
                }
              } else if (ke.key === 'Tab') {
                closePop();
              }
            };
            const onDocClick = e2 => {
              if (!pop.contains(e2.target) && !el.contains(e2.target)) closePop();
            };
            const renderMatches = (q, isLoading) => {
              listBox.innerHTML = '';
              renderedOpts = [];
              renderedRows = [];
              activeIdx = -1;
              if (isLoading) {
                const ld = document.createElement('div');
                ld.textContent = aionT('searching');
                ld.style.cssText = `flex-shrink:0;padding:6px 10px;font-size:12px;color:${popMuted};text-align:center;`;
                listBox.appendChild(ld);
              }
              const needle = isSearchable ? String(q || '').trim().toLowerCase() : '';
              const allMatches = needle ? opts.filter(o => o.label.toLowerCase().includes(needle) || o.value.toLowerCase().includes(needle)) : opts;
              const cap = isSearchable ? 100 : allMatches.length;
              const slice = allMatches.slice(0, cap);
              if (slice.length === 0) {
                if (!isLoading) {
                  const empty = document.createElement('div');
                  empty.textContent = aionT('no_results');
                  empty.style.cssText = `flex-shrink:0;padding:10px;font-size:12px;color:${popMuted};text-align:center;`;
                  listBox.appendChild(empty);
                }
                return;
              }
              let initialActive = -1;
              for (let i = 0; i < slice.length; i++) {
                const o = slice[i];
                const isSel = o.value === liveCurVal;
                if (isSel && initialActive < 0) initialActive = i;
                const row = document.createElement('div');
                const labelTxt = resolveText(o.label, null);
                row.setAttribute('role', 'option');
                row.setAttribute('aria-selected', String(isSel));
                row.textContent = labelTxt;
                row.title = labelTxt;
                row.style.cssText = `flex-shrink:0;min-height:32px;line-height:1.35;padding:7px 10px;border-radius:6px;font-size:13px;cursor:pointer;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;color:${isSel ? popAccent : popText};` + (isSel ? `background:${popActiveBg};font-weight:600;` : 'background:transparent;');
                row.addEventListener('mouseenter', () => updateActiveRow(i, false));
                row.addEventListener('click', () => { selectOption(o); });
                listBox.appendChild(row);
                renderedOpts.push(o);
                renderedRows.push(row);
              }
              if (initialActive >= 0) updateActiveRow(initialActive, false);
              else if (renderedRows.length > 0 && isSearchable) updateActiveRow(0, false);
            };
            if (searchInp) {
              searchInp.addEventListener('input', () => {
                const q = searchInp.value;
                renderMatches(q, hasSearchEv);
                if (searchBindSig) {
                  setSignalSafe(searchBindSig, coerceVal(searchBindSig, q));
                  recomputeComputedSignals();
                }
                if (hasSearchEv) {
                  if (debounceTimer) clearTimeout(debounceTimer);
                  const seq = ++searchSeq;
                  debounceTimer = setTimeout(async () => {
                    debounceTimer = null;
                    if (searchBindSig) {
                      setSignalSafe(searchBindSig, coerceVal(searchBindSig, q));
                      recomputeComputedSignals();
                    }
                    await runNodeEvent(ui, 'search', null, true);
                    if (!pop.isConnected || seq !== searchSeq) return;
                    opts = extractSelectOptions(ui);
                    renderMatches(searchInp.value, false);
                  }, searchDebounce);
                }
              });
              pop.appendChild(searchInp);
            }
            pop.appendChild(listBox);
            document.body.appendChild(pop);
            renderMatches('', false);
            const popH = pop.offsetHeight || 160;
            const spaceBelow = window.innerHeight - rect.bottom - 8;
            const topPos = (spaceBelow >= Math.min(popH, 200) || rect.top < spaceBelow)
              ? Math.min(rect.bottom + 4, Math.max(8, window.innerHeight - popH - 8))
              : Math.max(8, rect.top - popH - 4);
            pop.style.top = topPos + 'px';
            el.setAttribute('aria-expanded', 'true');
            setTimeout(() => {
              if (searchInp) searchInp.focus();
              document.addEventListener('click', onDocClick);
              document.addEventListener('keydown', onKeyDown);
            }, 0);
          };
          el.addEventListener('click', ev => {
            ev.stopPropagation();
            openSelectPop();
          });
          el.addEventListener('keydown', ke => {
            if (!closeCurrentPop && (ke.key === 'ArrowDown' || ke.key === 'ArrowUp')) {
              ke.preventDefault();
              ke.stopPropagation();
              openSelectPop();
            }
          });
        } else if (ui.widget === 'SW' || ui.widget === 'SWITCH') {
          const boundSig = getUiArg(ui, 'bind', 4);
          const offBg = resolveColor(getUiArg(ui, 'off', 2), '#CBD5E1');
          const onBg = resolveColor(getUiArg(ui, 'on', 3), '#2563EB');
          const isOn = boundSig ? truthy(sigVal(boundSig)) : false;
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
              const nextB = !truthy(sigVal(boundSig));
              setSignalSafe(boundSig, nextB);
              savePersisted();
            }
            await runNodeEvent(ui, 'change', null);
            await runNodeEvent(ui, 'tap', null);
            renderStage();
          };
        } else if (ui.widget === 'IMG') {
          el = document.createElement('img');
          el.className = 'aion-node';
          el.style.pointerEvents = 'none';
          el.style.flexShrink = '0';
          el.style.borderRadius = (getUiArg(ui, 'r', 2) ?? 0) + 'px';
          el.style.objectFit = getUiArg(ui, 'fit', 3) === 'contain' ? 'contain' : 'cover';
          el.style.background = '#E2E8F0';
          const altRaw = getUiArg(ui, 'alt', null);
          el.alt = (altRaw && typeof altRaw === 'object' && altRaw.kind)
            ? String(evalExpr(altRaw, null, itemCtx || null) ?? '')
            : resolveText(String(altRaw ?? ''), itemCtx || null);
          if (ui.body?.body_kind === 'text') {
            const nextSrc = resolveText(ui.body.value.template, itemCtx || null).trim();
            if (!nextSrc) {
              el.style.display = 'none';
            } else {
              el.onerror = () => { el.style.display = 'none'; };
              el.src = nextSrc;
            }
          }
        } else if (ui.widget === 'ICON') {
          const size = getUiArg(ui, 'size', 0) ?? 24;
          const color = resolveColor(getUiArg(ui, 'color', 1), '#0F172A');
          const name = ui.body?.body_kind === 'text'
            ? resolveText(ui.body.value.template, null).trim()
            : '';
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
          el = document.createElement('canvas');
          el.className = 'aion-node';
          el.setAttribute('data-aion-id', id);
          const hasEvents = (ui.events || []).length > 0;
          el.style.pointerEvents = hasEvents ? 'auto' : 'none';
          el.style.cursor = hasEvents ? 'crosshair' : 'default';
          el.style.touchAction = 'none';
          const initCw = Math.max(1, Number(box.width) || Number(getUiArg(ui, 'w', 0)) || 320);
          const initCh = Math.max(1, Number(box.height) || Number(getUiArg(ui, 'h', 1)) || 240);
          aionDrawCanvas(el, ui, initCw, initCh);
          postMountHooks.push(() => {
            const rect = typeof el.getBoundingClientRect === 'function' ? el.getBoundingClientRect() : null;
            const rw = (rect && rect.width > 0) ? rect.width : initCw;
            const rh = (rect && rect.height > 0) ? rect.height : initCh;
            aionDrawCanvas(el, ui, rw, rh);
            aionAttachCanvasObserver(id, el, ui, rw, rh);
          });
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
          el.className = 'aion-node aion-ring';
          el.style.position = 'relative';
          el.style.display = 'inline-flex';
          el.style.alignItems = 'center';
          el.style.justifyContent = 'center';
          el.style.pointerEvents = 'none';
          el.style.borderRadius = '50%';
          const thick = getUiArg(ui, 'thickness', 1) ?? 10;
          const track = resolveColor(getUiArg(ui, 'track', 2), '#E2E8F0');
          const fillC = resolveColor(getUiArg(ui, 'fill', 3) ?? getUiArg(ui, 'color', null), '#2563EB');
          const bindArg = getUiArg(ui, 'bind', 4);
          const pct = clampPct((bindArg && typeof bindArg === 'object' && bindArg.kind) ? evalExpr(bindArg, null, null) : sigVal(bindArg));
          const arc = document.createElement('div');
          arc.style.position = 'absolute';
          arc.style.inset = '0';
          arc.style.borderRadius = '50%';
          arc.style.background = 'conic-gradient(' + fillC + ' ' + (pct * 3.6) + 'deg, ' + track + ' 0)';
          const mask = 'radial-gradient(farthest-side, transparent calc(100% - ' + thick + 'px), #000 calc(100% - ' + thick + 'px))';
          arc.style.webkitMask = mask;
          arc.style.mask = mask;
          el.appendChild(arc);
          const lblRaw = getUiArg(ui, 'label', null);
          if (lblRaw !== undefined && lblRaw !== null && lblRaw !== '') {
            const lblTxt = (typeof lblRaw === 'object' && lblRaw.kind)
              ? String(evalExpr(lblRaw, null, null) ?? '')
              : resolveText(String(lblRaw));
            if (lblTxt) {
              const sp = document.createElement('span');
              sp.style.position = 'relative';
              sp.style.fontSize = Math.max(10, Math.round((Number(getUiArg(ui, 'size', 0) ?? 120)) * 0.24)) + 'px';
              sp.style.fontWeight = '600';
              sp.style.color = resolveThemeTokenColor('text') || '#0F172A';
              sp.textContent = lblTxt;
              el.appendChild(sp);
            }
          }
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
          const ch = Math.max(32, Math.round(box.height || 210));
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
            const fmtChartTick = (v) => {
              const av = Math.abs(v);
              if (av >= 1000000) return (v / 1000000).toFixed(av >= 10000000 ? 0 : 1).replace(/\.0$/, '') + 'M';
              if (av >= 10000) return (v / 1000).toFixed(av >= 100000 ? 0 : 1).replace(/\.0$/, '') + 'k';
              if (av >= 1000) return Math.round(v).toLocaleString('es-MX');
              return String(Math.round(v));
            };
            const fmtChartVal = (v, compact) => {
              const av = Math.abs(v);
              if (compact && av >= 1000) return fmtChartTick(v);
              return Number.isInteger(v) ? v.toLocaleString('es-MX') : v.toLocaleString('es-MX', { maximumFractionDigits: 2 });
            };
            if ((chartType === 'LineChart' || chartType === 'AreaChart') && items.length > 0) {
              const ys = items.map(it => Number(it.y ?? it.value ?? 0));
              const maxY = Math.max(1, ...ys) * 1.1;
              const minY = Math.min(0, ...ys);
              if (showAxes) {
                const maxLblLen = Math.max(fmtChartTick(maxY).length, fmtChartTick(minY).length);
                padL = Math.max(38, Math.min(72, Math.round(maxLblLen * labelSize * 0.68 + 14)));
              }
              const pw = Math.max(20, cw - padL - padR), ph = Math.max(20, ch - padT - padB);
              const curved = getUiArg(ui, 'curved', null) !== false;
              const fillArea = chartType === 'AreaChart' ? true : (getUiArg(ui, 'fill', null) !== false);
              const showDots = getUiArg(ui, 'show_dots', null) !== false;
              const dotInset = showDots ? 8 : 0;
              const plotW = Math.max(10, pw - dotInset * 2);
              let lastTickTxt = null;
              for (let g = 0; g <= 4; g++) {
                const gy = padT + (ph * g) / 4;
                if (showGrid) {
                  ctx.strokeStyle = 'rgba(148,163,184,0.22)'; ctx.lineWidth = 1;
                  ctx.beginPath(); ctx.moveTo(padL, gy); ctx.lineTo(padL + pw, gy); ctx.stroke();
                }
                if (showAxes) {
                  const tLbl = fmtChartTick(maxY - ((maxY - minY) * g) / 4);
                  if (tLbl !== lastTickTxt) {
                    addTxt(tLbl, padL - 8, gy, { align: 'right' });
                    lastTickTxt = tLbl;
                  }
                }
              }
              const pts = items.map((it, i) => ({
                x: padL + dotInset + (items.length === 1 ? plotW / 2 : (plotW * i) / (items.length - 1)),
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
              if (fillArea && pts.length > 1) {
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
              const maxRaw = Math.max(0, ...vals);
              const maxV = maxRaw > 0 ? maxRaw * 1.15 : 1;
              if (showAxes) {
                const maxLblLen = fmtChartTick(maxV).length;
                padL = Math.max(38, Math.min(72, Math.round(maxLblLen * labelSize * 0.68 + 14)));
              }
              const pw = Math.max(20, cw - padL - padR), ph = Math.max(20, ch - padT - padB);
              const barR = Number(getUiArg(ui, 'radius', null) ?? 6);
              if (maxRaw <= 0) {
                for (let g = 0; g <= 4; g++) {
                  const gy = padT + (ph * g) / 4;
                  if (showGrid) {
                    ctx.strokeStyle = 'rgba(148,163,184,0.22)'; ctx.lineWidth = 1;
                    ctx.beginPath(); ctx.moveTo(padL, gy); ctx.lineTo(padL + pw, gy); ctx.stroke();
                  }
                }
                if (showAxes) {
                  addTxt('1', padL - 8, padT, { align: 'right' });
                  addTxt('0', padL - 8, padT + ph, { align: 'right' });
                }
              } else {
                let lastTickTxt = null;
                for (let g = 0; g <= 4; g++) {
                  const gy = padT + (ph * g) / 4;
                  if (showGrid) {
                    ctx.strokeStyle = 'rgba(148,163,184,0.22)'; ctx.lineWidth = 1;
                    ctx.beginPath(); ctx.moveTo(padL, gy); ctx.lineTo(padL + pw, gy); ctx.stroke();
                  }
                  if (showAxes) {
                    const tLbl = fmtChartTick(maxV - (maxV * g) / 4);
                    if (tLbl !== lastTickTxt) {
                      addTxt(tLbl, padL - 8, gy, { align: 'right' });
                      lastTickTxt = tLbl;
                    }
                  }
                }
              }
              const slot = pw / items.length;
              const bw = Math.min(Number(getUiArg(ui, 'bar_width', null) ?? slot * 0.56), slot * 0.8);
              const maxXLen = items.reduce((m, it, i) => Math.max(m, String(it.label ?? i).length), 0);
              const estLblW = maxXLen * labelSize * 0.62 + 6;
              const lblStep = items.length > 1 && estLblW > slot ? Math.ceil(estLblW / Math.max(10, slot)) : 1;
              const compactVals = slot < 56;
              items.forEach((it, i) => {
                const v = Number(it.value ?? it.y ?? 0);
                const bh = maxRaw > 0 ? Math.max(2, (v / maxV) * ph) : 2;
                const bx = padL + slot * i + (slot - bw) / 2;
                const by = padT + ph - bh;
                ctx.fillStyle = resolveColor(it.color, palette[i % palette.length]);
                ctx.beginPath(); ctx.roundRect(bx, by, bw, bh, [barR, barR, 0, 0]); ctx.fill();
                if (showLabels && (i % lblStep === 0 || (i === items.length - 1 && (items.length - 1) % lblStep >= Math.ceil(lblStep * 0.7)))) {
                  addTxt(String(it.label ?? i), bx + bw / 2, padT + ph + 13, { align: 'center' });
                }
                if (showValues && (maxRaw > 0 || !compactVals)) {
                  addTxt(fmtChartVal(v, compactVals), bx + bw / 2, by - 9, { align: 'center', weight: 600, color: '#0F172A' });
                }
              });
            } else if (chartType === 'HorizontalBarChart' && items.length > 0) {
              const vals = items.map(it => Number(it.value ?? it.y ?? 0));
              const maxV = Math.max(1, ...vals) * 1.15;
              const barR = Number(getUiArg(ui, 'radius', null) ?? 6);
              const hPadL = showLabels ? 72 : 14, hPadR = showValues ? 40 : 16;
              const hpw = Math.max(20, cw - hPadL - hPadR), ph = Math.max(20, ch - padT - 14);
              if (showGrid) {
                ctx.strokeStyle = 'rgba(148,163,184,0.22)'; ctx.lineWidth = 1;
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
                  ctx.strokeStyle = 'rgba(148,163,184,0.22)'; ctx.lineWidth = 1;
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
                ctx.closePath(); ctx.strokeStyle = 'rgba(148,163,184,0.22)'; ctx.lineWidth = 1; ctx.stroke();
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
          const txtRole = getUiArg(ui, 'role', null);
          const txtTag = ['h1','h2','h3','h4','p','label'].includes(txtRole) ? txtRole : 'span';
          el = document.createElement(txtTag);
          el.className = 'aion-node aion-txt';
          if (txtTag !== 'span') { el.style.margin = '0'; el.style.fontFamily = 'inherit'; }
          const forRef = getUiArg(ui, 'for', null);
          if (txtTag === 'label' && typeof forRef === 'string' && forRef.startsWith('#')) {
            postMountHooks.push(() => {
              const tgt = elMap[forRef];
              if (!tgt) return;
              const field = (tgt.tagName === 'INPUT' || tgt.tagName === 'TEXTAREA' || tgt.tagName === 'SELECT') ? tgt : (tgt.children && tgt.children[0]);
              if (field) {
                field.id = 'aion_f_' + forRef.replace(/[^A-Za-z0-9_]/g, '_');
                el.htmlFor = field.id;
              }
            });
          }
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
          const isScrollXFlex = ui.widget === 'FLEX' && hasUiFlag(ui, 'scroll_x');
          const isStaticScrollList = ui.widget === 'LIST' && !hasUiFlag(ui, 'noscroll') && !getDynamicListSig(ui);
          el.style.pointerEvents = (ui.widget === 'LIST' || ui.widget === 'MODAL' || isScrollFlex || isScrollXFlex) ? 'auto' : 'none';
          if (ui.widget === 'NAV') {
            el.setAttribute('role', 'navigation');
          }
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
            el.style.backdropFilter = 'blur(3px)';
            el.style.webkitBackdropFilter = 'blur(3px)';
            const mAnim = getUiArg(ui, 'anim', null);
            const mMs = Number(getUiArg(ui, 'anim_ms', null) ?? 200);
            nextOpenModals.add(id);
            if (mAnim !== 'none' && !prevOpenModals.has(id)) el.style.animation = `aionFadeIn ${mMs}ms ease-out both`;
          }
          if (ui.widget === 'FLEX') {
            const fBg = resolveColor(getUiArg(ui, 'bg', null), null);
            const fBgEnd = resolveColor(getUiArg(ui, 'bg_end', null), null);
            const fGradDir = getUiArg(ui, 'grad_dir', null);
            const fR = getUiArg(ui, 'r', null);
            const fBorder = getUiArg(ui, 'border', null);
            const fBorderW = getUiArg(ui, 'border_w', null);
            applySurfaceBg(el, fBg, fBgEnd, fGradDir);
            if (fR !== undefined) el.style.borderRadius = fR + 'px';
            if (fBorder) applyBorderStyle(el, fBorder, fBorderW);
            applyShadowStyle(el, getUiArg(ui, 'shadow', null));
            applyVisualExtras(el, ui);
            if (isScrollFlex || isScrollXFlex) {
              const fDir = getUiArg(ui, 'dir', null);
              if (isScrollXFlex && isScrollFlex) {
                el.style.overflowX = 'auto';
                el.style.overflowY = 'auto';
              } else if (isScrollXFlex || fDir === 'h' || fDir === 'row') {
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
            const isNoScroll = hasUiFlag(ui, 'noscroll');
            el.style.overflow = isNoScroll ? 'visible' : 'auto';
            const listSig = getDynamicListSig(ui);
            if (listSig) {
              const vw = window.innerWidth;
              const lDir = getUiArg(ui, 'dir', 0);
              const lCols = (vw > 1100
                ? getUiArg(ui, 'cols_desktop', null)
                : (vw >= 600 ? (getUiArg(ui, 'cols_tablet', null) ?? getUiArg(ui, 'cols_desktop', null)) : getUiArg(ui, 'cols_mobile', null)))
                ?? getUiArg(ui, 'cols', null);
              const isGrid = Boolean(lCols && Number(lCols) > 0);
              const cols = isGrid ? Math.max(1, Number(lCols)) : 1;
              const isWrap = !isGrid && Boolean(getUiArg(ui, 'wrap', null));
              const isSnap = Boolean(getUiArg(ui, 'snap', null));
              const hasEndReached = (ui.events || []).some(ev => ev.event === 'end_reached');
              const isRow = !isGrid && (lDir === 'h' || lDir === 'row');
              if (!isNoScroll) {
                if (isRow) {
                  el.style.overflowX = 'auto';
                  el.style.overflowY = 'hidden';
                } else {
                  el.style.overflowY = 'auto';
                  el.style.overflowX = 'hidden';
                }
                el.style.overscrollBehavior = 'auto';
                el.style.contain = 'layout paint';
              }
              const gapPx = Number(getUiArg(ui, 'gap', 1) ?? 8);
              let items = Array.isArray(signals[listSig]) ? signals[listSig] : [];
              const tplId = ui.body?.body_kind === 'children' ? ui.body.value[0] : null;
              if (isSnap) el.style.scrollSnapType = isRow ? 'x mandatory' : 'y mandatory';
              if (tplId) {
                const swipeStart = getUiArg(ui, 'swipe_start', null);
                const swipeEnd = getUiArg(ui, 'swipe_end', null);
                const swipeable = !isRow && !isWrap && (swipeStart || swipeEnd);
                const isReorderable = hasUiFlag(ui, 'reorderable');
                const useDragHandle = hasUiFlag(ui, 'drag_handle');
                const hasReorderEvent = (ui.events || []).some(ev => ev.event === 'reorder');
                const tplUi = nodeMap[tplId];
                const tplBox = layout.boxes[tplId];
                const itemSizeRaw = isRow ? getUiNamedRaw(tplUi, 'w') : getUiNamedRaw(tplUi, 'h');
                const explicitItemSize = itemSizeRaw?.arg_kind === 'percent' ? 0 : (Number(isRow ? getUiArg(tplUi, 'w', null) : getUiArg(tplUi, 'h', null)) || 0);
                let rawItemSize = explicitItemSize || Number(isRow ? tplBox?.width : tplBox?.height) || 0;
                const scrollAncForList = findScrollAncestor(id);
                const sAncBox = scrollAncForList ? layout.boxes[scrollAncForList] : null;
                let listVp = isRow ? (box.width || vw) : (box.height || vh);
                if (listVp <= 0) {
                  listVp = Number(getUiArg(ui, isRow ? 'w' : 'h', null)) || (isRow ? Math.max(320, vw - 48) : Math.max(320, vh - box.y - 24));
                }
                if (rawItemSize <= 0 && items.length > 15 && !isWrap) {
                  const probe = renderDynamicNode(tplId, nodeMap, { item: items[0], index: 0 });
                  if (probe && document.body) {
                    probe.style.visibility = 'hidden';
                    probe.style.position = 'fixed';
                    probe.style.left = '-9999px';
                    probe.style.top = '-9999px';
                    probe.style.pointerEvents = 'none';
                    if (!isRow && box.width > 0) probe.style.width = (cols > 1 ? Math.floor((box.width - gapPx * (cols - 1)) / cols) : box.width) + 'px';
                    document.body.appendChild(probe);
                    rawItemSize = isRow ? probe.offsetWidth : probe.offsetHeight;
                    probe.remove();
                  }
                  if (rawItemSize <= 0) rawItemSize = isRow ? 140 : 48;
                }
                const collapsedInsideScrollAnc = !isRow && !isNoScroll && Boolean(scrollAncForList) && getUiArg(ui, 'h', null) === undefined && rawItemSize > 0 && box.height <= rawItemSize * 2;
                const useAncestorVirtualScroll = !isRow && !isWrap && Boolean(scrollAncForList) && (isNoScroll || collapsedInsideScrollAnc);
                if (useAncestorVirtualScroll && sAncBox && sAncBox.height > 0) {
                  listVp = sAncBox.height;
                }
                let stride = rawItemSize > 0 ? (rawItemSize + gapPx) : 0;
                let totalRows = Math.ceil(items.length / cols);
                const overscan = 4;
                const visibleRows = stride > 0 ? Math.max(1, Math.ceil(listVp / stride)) : totalRows;
                const canVirtualize = !isWrap && stride > 0 && listVp > 0 && (!isNoScroll || useAncestorVirtualScroll);
                const shouldVirtualize = canVirtualize && (totalRows > (visibleRows + overscan * 2) || items.length > 25);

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
                const checkEndReached = (scrollEl) => {
                  if (!hasEndReached) return;
                  const targetEl = scrollEl || el;
                  const pos = isRow ? targetEl.scrollLeft : targetEl.scrollTop;
                  const client = isRow ? targetEl.clientWidth : targetEl.clientHeight;
                  const total = isRow ? targetEl.scrollWidth : targetEl.scrollHeight;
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

                const buildRowEl = (index) => {
                  const item = items[index];
                  const rowEl = renderDynamicNode(tplId, nodeMap, { item, index });
                  if (!rowEl) return null;
                  let finalEl = swipeable
                    ? wrapSwipeRow(rowEl, swipeStart, swipeEnd, nodeMap, { item, index })
                    : rowEl;
                  if (isReorderable) {
                    finalEl = wrapReorderRow(finalEl, index, true);
                  } else {
                    finalEl.dataset.aionIdx = String(index);
                  }
                  if (isSnap) finalEl.style.scrollSnapAlign = 'start';
                  return finalEl;
                };

                const commitReorder = async (fromIdx, toIdx) => {
                  if (fromIdx === toIdx || fromIdx < 0 || toIdx < 0 || fromIdx >= items.length || toIdx >= items.length) return;
                  const movedItem = items[fromIdx];
                  if (hasReorderEvent) {
                    await runNodeEvent(ui, 'reorder', {
                      item: movedItem,
                      index: fromIdx,
                      locals: { from: fromIdx, to: toIdx },
                    });
                    return;
                  }
                  const cur = Array.isArray(signals[listSig]) ? signals[listSig] : items;
                  if (fromIdx >= cur.length || toIdx >= cur.length) return;
                  const next = cur.slice();
                  const [moved] = next.splice(fromIdx, 1);
                  next.splice(toIdx, 0, moved);
                  setSignalSafe(listSig, next);
                  recomputeComputedSignals();
                  savePersisted();
                  renderStage();
                };

                const prevCtrl = activeListControllers.get(id);
                if (prevCtrl && typeof prevCtrl.dispose === 'function') prevCtrl.dispose();

                if (shouldVirtualize) {
                  el.style.display = 'block';
                  el.dataset.virtual = 'true';
                  if (useAncestorVirtualScroll) {
                    el.style.overflow = 'visible';
                    el.style.contain = 'none';
                  }
                  let totalExtent = Math.max(0, totalRows * stride - gapPx);
                  const spacer = document.createElement('div');
                  spacer.style.position = 'relative';
                  spacer.style.width = isRow ? (totalExtent + 'px') : '100%';
                  spacer.style.height = isRow ? '100%' : (totalExtent + 'px');
                  const winEl = document.createElement('div');
                  winEl.style.position = 'absolute';
                  winEl.style.top = '0';
                  winEl.style.left = '0';
                  if (isRow) {
                    winEl.style.bottom = '0';
                  } else {
                    winEl.style.right = '0';
                  }
                  winEl.style.willChange = 'transform';
                  applyItemsLayout(winEl);
                  spacer.appendChild(winEl);
                  el.appendChild(spacer);

                  window.__aionListScroll = window.__aionListScroll || {};
                  const listOffsetInAnc = (useAncestorVirtualScroll && sAncBox) ? Math.max(0, box.y - sAncBox.y) : 0;
                  let savedScroll = Math.min(window.__aionListScroll[id] || 0, Math.max(0, totalExtent - listVp));
                  let lastFirst = -1, lastLast = -1, rafId = 0;
                  const rowCache = new Map();
                  const setWinOffset = (px) => {
                    if (isRow) {
                      winEl.style.left = px + 'px';
                      winEl.style.transform = 'none';
                    } else {
                      winEl.style.transform = 'translate3d(0,' + px + 'px,0)';
                    }
                  };
                  const renderWindow = (rawScrollPos) => {
                    if (totalRows <= 0) {
                      rowCache.clear();
                      winEl.replaceChildren();
                      lastFirst = -1;
                      lastLast = -1;
                      return;
                    }
                    const scrollPos = Math.max(0, rawScrollPos);
                    const effVp = useAncestorVirtualScroll
                      ? ((elMap[scrollAncForList]?.clientHeight) || listVp)
                      : ((isRow ? el.clientWidth : el.clientHeight) || listVp);
                    const firstRow = Math.max(0, Math.floor(scrollPos / stride) - overscan);
                    const lastRow = Math.min(totalRows - 1, Math.ceil((scrollPos + effVp) / stride) + overscan);
                    if (firstRow === lastFirst && lastRow === lastLast) return;
                    const prevStart = lastFirst >= 0 ? lastFirst * cols : -1;
                    const prevEnd = lastLast >= 0 ? Math.min(items.length - 1, (lastLast + 1) * cols - 1) : -1;
                    lastFirst = firstRow;
                    lastLast = lastRow;
                    setWinOffset(firstRow * stride);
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
                  const syncExtentDom = () => {
                    totalExtent = Math.max(0, totalRows * stride - gapPx);
                    spacer.style.width = isRow ? (totalExtent + 'px') : '100%';
                    spacer.style.height = isRow ? '100%' : (totalExtent + 'px');
                    if (useAncestorVirtualScroll) {
                      const targetH = Math.max(box.height, totalExtent);
                      el.style.height = targetH + 'px';
                      const deltaH = Math.max(0, targetH - box.height);
                      let anc = parentMap[id];
                      while (anc && anc !== scrollAncForList) {
                        const ancEl = elMap[anc];
                        const ancBox = layout.boxes[anc];
                        const ancUi = nodeMap[anc];
                        if (ancEl && ancBox && ancUi && getUiArg(ancUi, 'h', null) === undefined) {
                          ancEl.style.height = (ancBox.height + deltaH) + 'px';
                        }
                        anc = parentMap[anc];
                      }
                    }
                  };

                  syncExtentDom();
                  renderWindow(useAncestorVirtualScroll ? Math.max(0, savedScroll - listOffsetInAnc) : savedScroll);

                  if (useAncestorVirtualScroll) {
                    const ancEl = elMap[scrollAncForList];
                    if (ancEl) {
                      const onAncScroll = () => {
                        const pos = ancEl.scrollTop;
                        window.__aionListScroll[id] = pos;
                        checkEndReached(ancEl);
                        if (!rafId) {
                          rafId = requestAnimationFrame(() => {
                            rafId = 0;
                            renderWindow(Math.max(0, ancEl.scrollTop - listOffsetInAnc));
                          });
                        }
                      };
                      ancEl.addEventListener('scroll', onAncScroll, { passive: true });
                    }
                  } else {
                    el.addEventListener('scroll', () => {
                      const pos = isRow ? el.scrollLeft : el.scrollTop;
                      window.__aionListScroll[id] = pos;
                      checkEndReached(el);
                      if (!rafId) {
                        rafId = requestAnimationFrame(() => {
                          rafId = 0;
                          renderWindow(isRow ? el.scrollLeft : el.scrollTop);
                        });
                      }
                    }, { passive: true });
                  }

                  postMountHooks.push(() => {
                    if (useAncestorVirtualScroll) {
                      syncExtentDom();
                    }
                    if (explicitItemSize <= 0 && winEl.firstElementChild) {
                      const measured = isRow ? winEl.firstElementChild.offsetWidth : winEl.firstElementChild.offsetHeight;
                      if (measured > 0 && Math.abs(measured - rawItemSize) > 1) {
                        rawItemSize = measured;
                        stride = rawItemSize + gapPx;
                        syncExtentDom();
                        lastFirst = -1;
                        lastLast = -1;
                        const curPos = useAncestorVirtualScroll
                          ? Math.max(0, (elMap[scrollAncForList]?.scrollTop || savedScroll) - listOffsetInAnc)
                          : savedScroll;
                        renderWindow(curPos);
                      }
                    }
                    if (savedScroll > 0) {
                      if (useAncestorVirtualScroll && elMap[scrollAncForList]) {
                        elMap[scrollAncForList].scrollTop = savedScroll;
                      } else if (isRow) {
                        el.scrollLeft = savedScroll;
                      } else {
                        el.scrollTop = savedScroll;
                      }
                    }
                  });

                  const reorderCtrl = isReorderable
                    ? attachListReorder(el, {
                        getItems: () => items,
                        getItemsContainer: () => winEl,
                        getScrollEl: () => (useAncestorVirtualScroll ? (elMap[scrollAncForList] || el) : el),
                        isRow,
                        isGrid,
                        isWrap,
                        gapPx,
                        useDragHandle,
                        onDrop: commitReorder,
                      })
                    : null;

                  activeListControllers.set(id, {
                    listSig,
                    dispose() {
                      if (reorderCtrl) reorderCtrl.dispose();
                    },
                    updateItems(nextItems) {
                      items = Array.isArray(nextItems) ? nextItems : [];
                      totalRows = Math.ceil(items.length / cols);
                      endReachedFiredForLen = -1;
                      syncExtentDom();
                      lastFirst = -1;
                      lastLast = -1;
                      rowCache.clear();
                      if (useAncestorVirtualScroll) {
                        const ancEl = elMap[scrollAncForList];
                        const curPos = ancEl ? Math.max(0, ancEl.scrollTop - listOffsetInAnc) : 0;
                        renderWindow(curPos);
                      } else {
                        const maxScroll = Math.max(0, totalExtent - ((isRow ? el.clientWidth : el.clientHeight) || listVp));
                        let curPos = isRow ? el.scrollLeft : el.scrollTop;
                        if (curPos > maxScroll) {
                          curPos = maxScroll;
                          if (isRow) el.scrollLeft = curPos;
                          else el.scrollTop = curPos;
                          window.__aionListScroll[id] = curPos;
                        }
                        renderWindow(curPos);
                      }
                    }
                  });
                } else {
                  applyItemsLayout(el);
                  if (isNoScroll) {
                    postMountHooks.push(() => {
                      el.style.height = 'auto';
                      el.style.minHeight = box.height + 'px';
                    });
                  }
                  const populateNonVirtual = () => {
                    const frag = document.createDocumentFragment();
                    for (let index = 0; index < items.length; index++) {
                      const node = buildRowEl(index);
                      if (!node) continue;
                      node.style.contentVisibility = 'auto';
                      frag.appendChild(node);
                    }
                    el.replaceChildren(frag);
                  };
                  populateNonVirtual();
                  if (hasEndReached) {
                    el.addEventListener('scroll', () => checkEndReached(el), { passive: true });
                  }
                  const reorderCtrl = isReorderable
                    ? attachListReorder(el, {
                        getItems: () => items,
                        getItemsContainer: () => el,
                        getScrollEl: () => el,
                        isRow,
                        isGrid,
                        isWrap,
                        gapPx,
                        useDragHandle,
                        onDrop: commitReorder,
                      })
                    : null;

                  activeListControllers.set(id, {
                    listSig,
                    dispose() {
                      if (reorderCtrl) reorderCtrl.dispose();
                    },
                    updateItems(nextItems) {
                      items = Array.isArray(nextItems) ? nextItems : [];
                      totalRows = Math.ceil(items.length / cols);
                      endReachedFiredForLen = -1;
                      populateNonVirtual();
                    }
                  });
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

        const ariaLbl = getUiArg(ui, 'aria_label', null);
        if (ariaLbl !== null && ariaLbl !== undefined && ariaLbl !== '') {
          const ariaTgt = (el.tagName === 'DIV' && el.children && el.children[0] && /^(INPUT|TEXTAREA)$/.test(el.children[0].tagName)) ? el.children[0] : el;
          ariaTgt.setAttribute('aria-label', resolveText(String(ariaLbl), null));
        }
        applyTooltip(el, ui, null);
        if ((ui.events || []).some(ev => ev.event === 'context')) {
          el.style.pointerEvents = 'auto';
          el.addEventListener('contextmenu', e => {
            e.preventDefault();
            e.stopPropagation();
            runNodeEvent(ui, 'context', null);
          });
        }

        const flowParent = (ui.widget !== 'MODAL' && parentMap[id] && flowContainers.has(parentMap[id]) && elMap[parentMap[id]]) ? parentMap[id] : null;
        if (ui.widget === 'MODAL' || (flowParent && (ui.widget === 'FLEX' || ui.widget === 'BTN' || ui.widget === 'NAV' || (ui.widget === 'LIST' && !getDynamicListSig(ui))))) {
          flowContainers.add(id);
        }
        if (flowContainers.has(id)) {
          applyFlowContainerStyle(el, ui);
        }
        if (flowParent) {
          const parentUi = nodeMap[flowParent];
          const parentIsModal = parentUi?.widget === 'MODAL';
          const parentModalSheet = parentIsModal ? (getUiArg(parentUi, 'sheet', null) || 'center') : null;
          const parentDir = parentUi?.widget === 'FLEX'
            ? (getResponsiveRaw(parentUi, 'dir_mobile', 'dir_tablet', 'dir_desktop', 'dir', vw)?.value ?? getUiArg(parentUi, 'dir', 0))
            : (parentUi?.widget === 'NAV' || parentUi?.widget === 'BTN' ? 'row' : 'col');
          const parentColsRaw = parentUi?.widget === 'FLEX'
            ? getResponsiveRaw(parentUi, 'cols_mobile', 'cols_tablet', 'cols_desktop', 'cols', vw)
            : null;
          const parentIsGrid = !!(parentColsRaw && Number(parentColsRaw.value) > 0);
          const parentIsRow = !parentIsGrid && (parentDir === 'h' || parentDir === 'row');
          const hasInset = !!(getUiNamedRaw(ui, 'top') || getUiNamedRaw(ui, 'right') || getUiNamedRaw(ui, 'bottom') || getUiNamedRaw(ui, 'left'));
          const zRaw = getUiNamedRaw(ui, 'z');
          if (zRaw && typeof zRaw.value === 'number') el.style.zIndex = String(Math.round(zRaw.value));
          if (hasInset) {
            el.style.position = 'absolute';
            const tR = getUiNamedRaw(ui, 'top'), rR = getUiNamedRaw(ui, 'right'), bR = getUiNamedRaw(ui, 'bottom'), lR = getUiNamedRaw(ui, 'left');
            if (tR) el.style.top = dimToCss(tR) || '';
            if (rR) el.style.right = dimToCss(rR) || '';
            if (bR) el.style.bottom = dimToCss(bR) || '';
            if (lR) el.style.left = dimToCss(lR) || '';
          } else {
            el.style.position = 'relative';
          }
          const growVal = Number(getUiArg(ui, 'grow', null) ?? 0) || 0;
          const wRaw = getResponsiveRaw(ui, 'w_mobile', 'w_tablet', 'w_desktop', 'w', vw);
          const hRaw = getUiNamedRaw(ui, 'h');
          const maxWRaw = getUiNamedRaw(ui, 'max_w');
          const minWRaw = getUiNamedRaw(ui, 'min_w');
          if (maxWRaw) el.style.maxWidth = dimToCss(maxWRaw) || '';
          if (minWRaw) el.style.minWidth = dimToCss(minWRaw) || '';
          if (ui.widget === 'FLEX' && hasUiFlag(ui, 'center')) {
            el.style.marginLeft = 'auto';
            el.style.marginRight = 'auto';
          }
          if (wRaw) {
            const cssW = dimToCss(wRaw);
            if (wRaw.arg_kind !== 'percent' && wRaw.value === 0 && growVal > 0 && parentIsRow) {
              el.style.width = '0px';
              el.style.flexGrow = String(growVal);
              el.style.flexShrink = '1';
              el.style.minWidth = '0';
            } else {
              if (cssW) el.style.width = cssW;
              if (growVal > 0 && parentIsRow) {
                el.style.flexGrow = String(growVal);
                el.style.flexShrink = '1';
                el.style.minWidth = '0';
              } else if (wRaw.arg_kind !== 'percent') {
                el.style.flexShrink = '0';
              }
            }
          } else if (ui.widget === 'TXT') {
            if (hasUiFlag(ui, 'wrap') || hasUiFlag(ui, 'ellipsis')) {
              el.style.width = parentIsRow ? 'auto' : '100%';
              el.style.flexShrink = '1';
              el.style.minWidth = '0';
              if (growVal > 0) el.style.flexGrow = String(growVal);
            } else if (growVal > 0) {
              el.style.width = 'auto';
              el.style.flexGrow = String(growVal);
              el.style.flexShrink = '1';
              el.style.minWidth = '0';
            } else {
              el.style.width = 'auto';
              el.style.flexShrink = '0';
            }
          } else if (ui.widget === 'FLEX' || ui.widget === 'LIST' || ui.widget === 'NAV' || ui.widget === 'ROUTER') {
            if (growVal > 0 && parentIsRow) {
              el.style.width = 'auto';
              el.style.flexGrow = String(growVal);
              el.style.flexShrink = '1';
              if (!minWRaw) el.style.minWidth = '0';
            } else if (parentIsModal) {
              el.style.width = box.width > 0 ? (box.width + 'px') : 'auto';
              el.style.maxWidth = 'calc(100% - 32px)';
            } else if (parentIsRow) {
              if (ui.widget === 'ROUTER' || ui.widget === 'LIST') {
                // Inside dir:row without explicit w:/grow:, ROUTER and LIST fill remaining row space
                // (100% when sole child, remaining width alongside siblings), matching Taffy.
                el.style.width = 'auto';
                el.style.flexGrow = '1';
                el.style.flexShrink = '1';
                el.style.flexBasis = '0';
                if (!minWRaw) el.style.minWidth = '0';
              } else {
                // FLEX / NAV inside dir:row without explicit w:/grow: size to intrinsic content.
                el.style.width = 'auto';
                if (hasUiFlag(ui, 'wrap') || hasUiFlag(ui, 'scroll') || hasUiFlag(ui, 'scroll_x')) {
                  el.style.flexShrink = '1';
                  if (!minWRaw) el.style.minWidth = '0';
                } else {
                  el.style.flexShrink = '0';
                }
              }
            } else {
              el.style.width = '100%';
            }
          } else if (ui.widget === 'BTN') {
            const wPos = getUiArg(ui, 'w', 0);
            el.style.boxSizing = 'border-box';
            if (wPos !== undefined && wPos !== null) {
              el.style.width = box.width + 'px';
              el.style.flexShrink = growVal > 0 ? '1' : '0';
              if (growVal > 0) {
                el.style.flexGrow = String(growVal);
                if (!minWRaw) el.style.minWidth = '0';
              }
            } else if (growVal > 0) {
              el.style.width = 'auto';
              el.style.flexGrow = String(growVal);
              el.style.flexShrink = '1';
              if (!minWRaw) el.style.minWidth = '0';
            } else {
              el.style.width = 'auto';
              el.style.flexShrink = '0';
            }
          } else {
            el.style.width = box.width + 'px';
            el.style.flexShrink = growVal > 0 ? '1' : '0';
            if (growVal > 0) {
              el.style.flexGrow = String(growVal);
              el.style.minWidth = '0';
            }
          }
          if (hRaw) {
            const cssH = dimToCss(hRaw);
            if (hRaw.arg_kind !== 'percent' && hRaw.value === 0 && growVal > 0 && !parentIsRow) {
              el.style.height = '0px';
              el.style.flexGrow = String(growVal);
              el.style.flexShrink = '1';
              el.style.minHeight = '0';
            } else {
              if (cssH) el.style.height = cssH;
              if (!parentIsRow) el.style.flexShrink = '0';
            }
          } else if (ui.widget === 'TXT') {
            el.style.height = 'auto';
            if (hasUiFlag(ui, 'wrap')) {
              el.style.display = 'block';
              el.style.whiteSpace = 'normal';
              el.style.overflowWrap = 'break-word';
              el.style.wordBreak = 'break-word';
              if (getUiArg(ui, 'line_height', null) === undefined) el.style.lineHeight = '1.35';
            } else if (getUiArg(ui, 'line_height', null) === undefined) {
              el.style.lineHeight = '1.25';
            }
          } else if (ui.widget === 'FLEX') {
            if (parentIsModal && parentModalSheet === 'right') {
              el.style.height = '100%';
            } else if (growVal > 0 && !parentIsRow) {
              el.style.height = 'auto';
              el.style.flexGrow = String(growVal);
              el.style.flexShrink = '1';
              el.style.minHeight = '0';
            } else {
              el.style.height = 'auto';
              if (!parentIsRow) el.style.flexShrink = '0';
              if (parentIsModal && !hasUiFlag(ui, 'scroll')) {
                el.style.maxHeight = parentModalSheet === 'bottom' ? '90%' : 'calc(100% - 32px)';
                el.style.overflowY = 'auto';
                el.style.pointerEvents = 'auto';
              }
            }
          } else if (ui.widget === 'LIST') {
            if (hasUiFlag(ui, 'noscroll')) {
              el.style.height = 'auto';
            } else if (growVal > 0 && !parentIsRow) {
              el.style.height = '0px';
              el.style.flexGrow = String(growVal);
              el.style.flexShrink = '1';
              el.style.minHeight = '0';
            } else {
              el.style.height = box.height > 0 ? (box.height + 'px') : 'auto';
            }
          } else {
            el.style.height = box.height + 'px';
            if (!parentIsRow) el.style.flexShrink = '0';
          }
          const isInteractiveNode = parentIsModal
            || ui.widget === 'BTN' || ui.widget === 'INP'
            || ui.widget === 'SEL' || ui.widget === 'SELECT'
            || ui.widget === 'SW' || ui.widget === 'SWITCH'
            || ui.widget === 'CANVAS' || ui.widget === 'LIST'
            || ui.widget === 'MODAL'
            || (ui.events || []).some(ev => ev.event === 'tap' || ev.event === 'change' || ev.event === 'drag' || ev.event === 'hover' || ev.event === 'context');
          if (isInteractiveNode) el.style.pointerEvents = 'auto';
          const pEl = elMap[flowParent];
          let inserted = false;
          if (insertOrdered && typeof pEl.insertBefore === 'function' && parentUi?.body?.body_kind === 'children' && Array.isArray(parentUi.body.value)) {
            const sibs = parentUi.body.value;
            const myIdx = sibs.indexOf(id);
            if (myIdx >= 0) {
              for (let si = myIdx + 1; si < sibs.length; si++) {
                const nextEl = elMap[sibs[si]];
                if (nextEl && nextEl.parentNode === pEl) {
                  pEl.insertBefore(el, nextEl);
                  inserted = true;
                  break;
                }
              }
            }
          }
          if (!inserted) pEl.appendChild(el);
        } else {
          const hasExplicitInset = !!(getUiNamedRaw(ui, 'top') || getUiNamedRaw(ui, 'right') || getUiNamedRaw(ui, 'bottom') || getUiNamedRaw(ui, 'left'));
          const zRaw = getUiNamedRaw(ui, 'z');
          if (zRaw && typeof zRaw.value === 'number') el.style.zIndex = String(Math.round(zRaw.value));
          if (ui.widget === 'MODAL') {
            el.style.position = 'fixed';
            el.style.inset = '0';
            el.style.width = '100%';
            el.style.height = '100%';
            el.style.zIndex = el.style.zIndex || '90';
            stage.appendChild(el);
          } else if (ui.widget === 'ROOT') {
            el.style.position = 'relative';
            el.style.width = '100%';
            el.style.height = '100%';
            stage.appendChild(el);
          } else if (hasExplicitInset) {
            el.style.position = 'absolute';
            const tR = getUiNamedRaw(ui, 'top'), rR = getUiNamedRaw(ui, 'right'), bR = getUiNamedRaw(ui, 'bottom'), lR = getUiNamedRaw(ui, 'left');
            if (tR) el.style.top = dimToCss(tR) || '';
            if (rR) el.style.right = dimToCss(rR) || '';
            if (bR) el.style.bottom = dimToCss(bR) || '';
            if (lR) el.style.left = dimToCss(lR) || '';
            const scrollAnc = findScrollAncestor(id);
            (scrollAnc ? elMap[scrollAnc] : stage).appendChild(el);
          } else {
            const scrollAnc = findScrollAncestor(id);
            const autoRootFlowH = flowContainers.has(id) && ui.widget === 'FLEX' && !getUiNamedRaw(ui, 'h') && !scrollContainers.has(id);
            if (scrollAnc) {
              el.style.position = 'relative';
              el.style.width = '100%';
              el.style.height = autoRootFlowH ? 'auto' : (box.height + 'px');
              elMap[scrollAnc].appendChild(el);
            } else {
              el.style.position = 'relative';
              el.style.width = '100%';
              el.style.height = autoRootFlowH ? 'auto' : (ui.widget === 'ROUTER' || ui.widget === 'LIST' ? '100%' : box.height + 'px');
              stage.appendChild(el);
            }
          }
        }
        el.dataset.aionId = el.dataset.aionId || id;
        elMap[id] = el;
        mountedNodes.set(id, el);
        mountedMeta.set(id, { visible: true, widget: ui.widget, parent: parentMap[id] || null });
      
        return true;
      }

      // Incremental DOM Reconciliation (Hito 25): avoid stage.innerHTML = "" on reactive updates,
      // including surgical mount/unmount for visible: and MODAL open: toggles.
      if (canReconcile) {
        for (const [mid, mel] of mountedNodes.entries()) elMap[mid] = mel;
        openModalIds = nextOpenModals;
        const changed = aionCollectDirtySignals();
        const dirtyNodes = new Set();
        for (const sigId of changed) {
          const subs = signalSubscribers.get(sigId);
          if (subs) {
            for (const nid of subs) dirtyNodes.add(nid);
          }
        }
        let needsStructuralRemount = false;
        const toMount = [];
        for (const nid of dirtyNodes) {
          const ui = nodeMap[nid];
          if (!ui) continue;
          const nowVis = isNodeVisible(nid, nodeMap, parentMap);
          const meta = mountedMeta.get(nid);
          const wasVis = meta ? meta.visible : mountedNodes.has(nid);
          if (nowVis !== wasVis) {
            if (!nowVis) {
              if (mountedNodes.has(nid)) aionDisposeSubtree(nid, nodeMap);
              delete elMap[nid];
              nextOpenModals.delete(nid);
              mountedMeta.set(nid, { visible: false, widget: ui.widget, parent: parentMap[nid] || null });
            } else {
              toMount.push(nid);
            }
            continue;
          }
          if (!nowVis) continue;
          const el = mountedNodes.get(nid);
          if (!el) {
            toMount.push(nid);
            continue;
          }
          if (!aionPatchNodeInPlace(nid, ui, el, layout)) {
            needsStructuralRemount = true;
            break;
          }
        }
        if (!needsStructuralRemount && toMount.length > 0) {
          const mountSet = new Set(toMount);
          // Expand any newly shown subtree to include visible descendants in paint order
          const collectVisSubtree = (rootId, outSet) => {
            outSet.add(rootId);
            const rUi = nodeMap[rootId];
            if (rUi?.body?.body_kind === 'children' && Array.isArray(rUi.body.value)) {
              for (const cid of rUi.body.value) {
                if (isNodeVisible(cid, nodeMap, parentMap) && !mountedNodes.has(cid)) {
                  collectVisSubtree(cid, outSet);
                }
              }
            }
          };
          const fullMountSet = new Set();
          for (const nid of mountSet) {
            if (mountedNodes.has(nid)) continue;
            const ui = nodeMap[nid];
            const pId = parentMap[nid];
            const parentReady = (ui?.widget === 'MODAL') || !pId || mountedNodes.has(pId) || mountSet.has(pId);
            if (!parentReady) {
              needsStructuralRemount = true;
              break;
            }
            collectVisSubtree(nid, fullMountSet);
          }
          if (!needsStructuralRemount) {
            for (const pid of layout.paint_order) {
              if (!fullMountSet.has(pid)) continue;
              if (mountedNodes.has(pid)) continue;
              const isSubtreeRoot = mountSet.has(pid);
              mountSingleNode(pid, isSubtreeRoot);
            }
            for (let hi = 0; hi < postMountHooks.length; hi++) postMountHooks[hi]();
          }
        }
        if (!needsStructuralRemount) {
          aionLastFlowContainers = flowContainers;
          aionLastScrollContainers = scrollContainers;
          if (changed.size > 0 && typeof aionAfterSignalsUI === 'function') aionAfterSignalsUI();
          aionSnapshotSignals();
          return;
        }
      }

      // Full mount / structural remount (first render, route change, breakpoint change, or Hot Reload)
      const prevActive = document.activeElement;
      const focusSnapshot = (prevActive && prevActive.dataset && prevActive.dataset.aionId)
        ? {
            id: prevActive.dataset.aionId,
            start: typeof prevActive.selectionStart === 'number' ? prevActive.selectionStart : null,
            end: typeof prevActive.selectionEnd === 'number' ? prevActive.selectionEnd : null
          }
        : null;
      aionClearMounted();
      dirtySignals.clear();
      flowContainers.clear();
      scrollContainers.clear();
      for (const fid of layout.paint_order) {
        const u = nodeMap[fid];
        if (!u || u.node_type !== 'ui') continue;
        if (u.widget === 'ROOT' || u.widget === 'FLEX' || u.widget === 'NAV' || u.widget === 'ROUTER' || u.widget === 'MODAL') {
          flowContainers.add(fid);
        }
        if (u.widget === 'MODAL') continue;
        scanFlowFlags(fid);
      }
      const isDevShell = (typeof AION_RUNTIME_MODE !== 'undefined' && AION_RUNTIME_MODE === 'dev');
      if (isDevShell) {
        stage.style.width = vp.width + 'px';
        stage.style.height = vp.height + 'px';
      } else {
        stage.style.width = '100%';
        stage.style.height = '100%';
      }
      const fullOpenModals = new Set();
      openModalIds = fullOpenModals;
      nextOpenModals.clear();
      stage.innerHTML = '';
      for (const k of Object.keys(elMap)) delete elMap[k];
      postMountHooks.length = 0;

      for (const id of layout.paint_order) {
        mountSingleNode(id, false);
      }
      aionLastFlowContainers = new Set(flowContainers);
      aionLastScrollContainers = new Set(scrollContainers);
      openModalIds = nextOpenModals;
      for (let hi = 0; hi < postMountHooks.length; hi++) postMountHooks[hi]();
      mountedProgramRef = bundle.program;
      mountedViewportKey = vpKey;
      aionLastRenderedRouters = { ...activeScreens };
      // Record hidden nodes that have signal dependencies so visibility flips trigger remount
      for (const nid of nodeDependencies.keys()) {
        if (!mountedNodes.has(nid)) {
          mountedMeta.set(nid, { visible: false, widget: nodeMap[nid]?.widget || null, parent: parentMap[nid] || null });
        }
      }
      aionSnapshotSignals();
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

