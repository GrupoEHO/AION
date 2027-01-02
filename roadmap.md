# ROADMAP DE DESARROLLO: AION (AI-Oriented Native Full-Stack Language)

## REGLAS DE EJECUCIÓN PARA EL AGENTE (ANTIGRAVITY)
1. **Cumplimiento obligatorio de guías AI-First:** Antes de realizar cualquier cambio, lee y respeta [DESIGN_GUIDELINES.md](./DESIGN_GUIDELINES.md) y [ARCHITECTURE.md](./ARCHITECTURE.md).
2. **Un Hito a la vez:** Completa todas las tareas de un hito antes de pasar al siguiente.
3. **Cero Regresiones:** Después de cada hito, ejecuta `cargo test --workspace`. Todos los tests anteriores y nuevos deben pasar (0 failed).
4. **Actualización de Estado:** Marca cada tarea completada cambiando `[ ]` por `[x]` en este archivo.
5. **Aislamiento de Dependencias:** Mantén `aion-runtime-net` y `aion-runtime-ui` agnósticos a proveedores; toda integración externa (MongoDB, Firebase) debe implementarse como un crate separado que implemente el trait `ExtPlugin` de `aion-ext`.

---

## HITO 1: Núcleo del Lenguaje, Parser y Verificador [COMPLETADO]
- [x] Estructura del Cargo Workspace (`aion-ast`, `aion-parser`, `aion-ext`, `aion-checker`, `aion-runtime-net`, `aion-cli`).
- [x] `aion-ast`: Grafo plano, tipos primitivos/compuestos, motor de parches transaccionales (`ADD`, `PATCH`, `DEL`) y diagnósticos JSON.
- [x] `aion-parser`: Lexer y Parser (`chumsky`) con errores léxicos/sintácticos en JSON.
- [x] `aion-ext`: Cargador/validador de manifiestos ABI v1, `ExtRegistry` y generador WIT.
- [x] `aion-checker`: Validación de tipos, ciclos (`E_CIRCULAR_REF`), llamadas `#EXT` y obligatoriedad de `@err`.

---

## HITO 2: Runtime de Backend Genérico (`aion-runtime-net`) [COMPLETADO]
**Objetivo:** Ejecutar un grafo AION compilado como un servidor HTTP real con soporte Protobuf y pipeline de middlewares genéricos.

- [x] **2.1 Motor de Ejecución de Expresiones (Eval):** Implementar un evaluador ligero en `aion-runtime-net` capaz de ejecutar sentencias dentro de `#MW` y `#API` (`let`, `ctx.hdr`, `ctx.set`, `ctx.get`, llamadas a `ExtRegistry`, `? ERR(status, msg)`, `-> NEXT`, `-> RET`).
- [x] **2.2 Servidor HTTP Genérico (`axum` + `tokio`):** Construir un `Router` dinámico a partir de los nodos `#SRV` y `#API` del AST.
- [x] **2.3 Pipeline de Middlewares (`#MW`):** Encadenar los middlewares declarados en cada `#API` antes de ejecutar el handler. Si un middleware devuelve `ERR(code, msg)`, abortar la petición con ese HTTP status.
- [x] **2.4 Serialización Nativa Protobuf + Fallback JSON:**
  - Generar descriptores Protobuf a partir de los nodos `#M` y los bloques `IN`/`OUT` de `#API`.
  - Soportar `Content-Type: application/x-protobuf` (binario) y `application/json` (fallback para debugging) según el header `Accept`/`Content-Type`.
  - Exponer un endpoint automático `GET /__aion/schema.proto` que sirva el `.proto` generado.
- [x] **2.5 Verificación:** Escribir tests de integración usando `tower::ServiceExt` (sin levantar puertos reales) probando:
  1. Petición rechazada por `#MW0` con `401` cuando falta el header `Authorization`.
  2. Petición exitosa a `#API0` en formato JSON y en formato Protobuf binario usando un plugin mock en `ExtRegistry`.

---

## HITO 3: Plugins Externos Reales (`plugins/aion-ext-mongo` y `plugins/aion-ext-firebase`) [COMPLETADO]
**Objetivo:** Reemplazar los mocks por implementaciones reales desacopladas del núcleo.

- [x] **3.1 Crate `aion-ext-firebase`:**
  - Implementar `ExtPlugin` para `aion/firebase-auth@2.0.0`.
  - Implementar `verify(bearer, project_id)` validando JWT RS256 contra el endpoint JWKS de Google (con caché en memoria de llaves públicas).
  - Incluir un modo de test con llaves RSA locales generadas en memoria para pruebas *offline*.
- [x] **3.2 Crate `aion-ext-mongo`:**
  - Implementar `ExtPlugin` para `aion/mongo@1.2.0` usando el driver oficial `mongodb` de Rust.
  - Soportar `connect`, `find_one`, `ins`, `upd`, `del` traduciendo `map<str,any>` a BSON dinámicamente.
- [x] **3.3 Verificación:** Tests unitarios en ambos crates validando su conformidad estricta contra sus respectivos manifiestos JSON ABI.

---

## HITO 4: Motor de Layout, Reactividad y Verificador Visual (`aion-runtime-ui`) [COMPLETADO]
**Objetivo:** Habilitar la capa de interfaz gráfica multiplataforma empezando por el motor headless (layout + estado) antes de la GPU.

- [x] **4.1 Activar `aion-runtime-ui` en el Workspace.**
- [x] **4.2 Motor de Reactividad (`Signals`):** Implementar el grafo de dependencias entre nodos `#S` y nodos `#N`. Al mutar `#S0`, marcar como *dirty* únicamente los nodos `#N` suscritos.
- [x] **4.3 Motor de Layout (`taffy`):** Traducir nodos `#N` (`ROOT`, `FLEX`, `TXT`, `BTN`) a un árbol de layout `taffy` y calcular cajas (`x, y, width, height`) para viewports estándar (Móvil `390x844`, Desktop `1440x900`).
- [x] **4.4 Verificador de Layout en Tiempo de Compilación (`aion-checker`):**
  - Detectar *overflow* (hijos que exceden el contenedor padre sin scroll) y emitir error JSON `E_UI_OVERFLOW` con `fix_hint`.
- [x] **4.5 Renderizador GPU (`wgpu` + `cosmic-text`):**
  - Dibujar primitivas básicas (rectángulos con border-radius, colores hex, texto) en una ventana de escritorio nativa (target inicial) y preparar la compilación a WebAssembly (`wasm32-unknown-unknown`).
- [x] **4.6 Verificación:** Tests unitarios que calculen el layout del ejemplo de `ARCHITECTURE.md` y validen que `E_UI_OVERFLOW` se dispara cuando un botón de `500px` se coloca dentro de un viewport móvil de `390px`.

---

## HITO 5: Puente Full-Stack (`CALL(#API...)`) [COMPLETADO]
**Objetivo:** Conectar la UI con el Backend usando el mismo contrato tipado.

- [x] **5.1 Cliente HTTP/Protobuf en `aion-runtime-ui`:** Implementar la ejecución de `@tap->CALL(#API0, {...})` serializando el payload `IN` en Protobuf, enviándolo al `#SRV` correspondiente y deserializando `OUT` hacia el estado `#S` asignado.
- [x] **5.2 Manejo de Estados `@loading` y `@err`:** Conectar los callbacks de error (`TOAST`, mutación de estado) ante fallos de red o respuestas HTTP 4xx/5xx.
- [x] **5.3 Verificación:** Test *end-to-end* en memoria donde un evento sintético `@tap` en `#N3` dispara una llamada real a `#API0` en `aion-runtime-net` y actualiza `#S0`.

---

## HITO 6: CLI y Servidor MCP para Autocorrección Autónoma (`aion-cli`) [COMPLETADO]
**Objetivo:** Permitir que cualquier LLM edite, compile y pruebe aplicaciones AION de forma autónoma.

- [x] **6.1 Comandos CLI:**
  - `aion parse <file>`: Devuelve AST o errores JSON.
  - `aion check <file>`: Ejecuta `aion-checker` (tipos + `#EXT` + layout) y devuelve JSON.
  - `aion patch <file> <patch.json>`: Aplica `PatchDelta` transaccionalmente y valida.
  - `aion run <file>`: Levanta `aion-runtime-net` con los plugins cargados.
- [x] **6.2 Servidor MCP (Model Context Protocol) sobre `stdio`:** Exponer las herramientas `aion_check`, `aion_patch`, `aion_inspect_ext` y `aion_layout_tree` para integración directa con agentes de IA.

---

## HITO 7: Ecosistema Multiplataforma, `aion/ui` y Plugins WASM [COMPLETADO]
**Objetivo:** Llevar AION de un prototipo a una plataforma full-stack multiplataforma lista para producción con librería estándar UI, paridad de eventos y ecosistema extensible sin registro central.

- [x] **7.1 Librería Estándar UI (`#USE "aion/ui"`) y Componentes Planos (`#CMP` + `#SLOT`):**
  - Kit de componentes embebido (`UiBtn`, `UiCard`, `UiTextField`, `UiDropdown`, `UiSearchSelect`, `UiDialog`, `UiSidebar`, `UiDataTable`, `UiResponsiveRow`, etc.) 100% en AION puro sobre las 16 primitivas congeladas.
  - Helpers declarativos de colecciones (`UPDATE_WHERE`, `REMOVE_WHERE`, `FILTER`, `FILTER_CONTAINS`, `SORT_BY`, `SUM_WHERE`, `CLAMP`, `MAP_GET`) y `SWIPE` en `LIST`.
  - Modularidad multi-archivo 1:1 con `#USE` recursivo y diagnóstico de colisiones.
- [x] **7.2 Targets Móviles y Web (`build web`, `build android`, `build ios`, `build ipa`):**
  - Preview web con Hot Reload (`aion web`), runtime WebAssembly (`aion-web-wasm`), `aion dev android` y soporte `aion/sqlite` nativo en Android (`SQLiteDatabase`) e iOS (`SQLite3`).
  - Suite de conformidad multiplataforma (`aion conformance`) y benchmarks reproducibles (AION vs React+TS vs Flutter, y backend AION vs Go vs Node vs Rust).
- [x] **7.3 Plugins `#EXT` Dinámicos (WASM + Nativos) y Dispositivo:**
  - Runtime WebAssembly (`wasmi` con *fuel*, sandbox de capacidades y *pooling* de instancias), `aion ext install/sync` vía GitHub y `aion.lock` con pinning SHA-256.
  - Plugins nativos y de dispositivo: `aion/desktop@1.0.0`, `aion/biometrics@1.0.0` (con soporte `Info.plist` en iOS y servicios híbridos cliente), `aion/camera`, `aion/barcode`, `aion/fcm`, `aion/firestore`, `aion/firebase-storage`, `aion/ws`, `aion/offline@1.0.0` (caché multi-empresa por `cid`, `is_online` y cola FIFO `queue_push`/`queue_drain` en Web/Desktop/Android/iOS/`aion_sim`), `aion/pdf@1.2.0` (QR vectorial nativo `qr` y panel fiscal CFDI 4.0 `qr_panel`), `aion/sat`.
- [x] **7.4 Ergonomía MCP Extendida (16 herramientas):**
  - `aion_create`, `aion_spec`, `aion_query`, `aion_sim` (simulador headless determinista), `aion check --fix` con `suggested_patch` y herramientas `aion_build_*`.

---

## HITO 8: Compilación Nativa/AOT, Seguridad, Rendimiento y Targets IoT/Desktop [COMPLETADO]
**Objetivo:** Eliminar dependencias de compilación en despliegue, endurecer la seguridad por defecto y expandir AION a escritorio nativo, servidores AOT y microcontroladores.

- [x] **8.1 Compilador AOT de Backend (`aion build server`) y Rendimiento:**
  - Generación de código Rust/Axum AOT con soporte nativo `RustExtSpec` (`aion/http`, `aion/sqlite`).
  - Optimizaciones en `aion-runtime-net` (zero-clone en locales/miembros, `LIST_PUSH` in-place, caché lock-free de regex).
- [x] **8.2 Builds *Standalone* Zero-Rust (`AIONBIN1`):**
  - Empaquetado de binarios autónomos mediante *stubs* precompilados (`aion-server-stub`, `aion-desktop-stub`, `aion-embedded-stub`) y flujo de publicación en GitHub Releases.
  - Targets `aion build desktop`, `aion build windows`, `aion build embedded` y `aion build esp32` (generación C para ESP-IDF con manifiestos `aion/esp32-gpio`, `adc`, `i2c`, `wifi`, `mqtt`).
- [x] **8.3 Endurecimiento de Seguridad por Defecto:**
  - Protección SSRF y sandbox en `aion/http` y `aion/fs`, detección estática `E_DYNAMIC_SQL` y `W_CFG_EXPOSURE`.
  - Controles declarativos en `#SRV`: `cors`, `cors_env`, `cors_credentials`, `cors_headers`, `rate_limit`, `rate_window_ms`, `max_body` y `timeout_ms`.

---

## HITO 9: Madurez del Lenguaje, IR Compartida, `#THEME`, `#TEST` y Release `v0.2.0` [COMPLETADO]
**Objetivo:** Cerrar los huecos del sistema de tipos y ergonomía para aplicaciones grandes, eliminar la duplicación entre targets mediante una IR compartida y modularización del verificador, y publicar el corte `v0.2.0`.

- [x] **9.1 Sistema de Tipos Estricto y Acciones Parametrizadas (`aion-core`):**
  - Enums nominales planos (`#E_<Nombre>:ENUM{Val1, Val2, ...}`) verificados estáticamente por `aion-checker` (cero strings mágicos en estados finitos) y soportados en `aion_spec`, Protobuf y todos los targets.
  - Tipo opcional explícito (`opt<T>`) con operador de respaldo `??` para consultas que pueden no devolver resultado (`find_one`, `query_one`, `FIND`) y campos opcionales en `#M`.
  - Parámetros tipados en acciones nombradas (`#ACT_<id>(param:tipo) { ... }` e invocación `RUN(#ACT_<id>, arg)`), eliminando señales temporales repetitivas en filas de `LIST` y botones.
  - Validaciones declarativas y valores por defecto en campos de `#M` (rangos, longitud mínima/máxima, defaults).
- [x] **9.2 Tokens de Diseño (`#THEME`) y Testing Nativo (`#TEST`):**
  - Nodo declarativo `#THEME` (paletas `light`/`dark` y tokens semánticos verificados estáticamente: `theme.primary`, `theme.surface`, `theme.text`, etc.) integrado en `aion/ui` y en todos los targets visuales sin alterar las 16 primitivas congeladas.
  - Bloques `#TEST_<nombre>` de primera clase en `.aion` ejecutables con `aion test <file.aion>` (pruebas deterministas headless de UI sobre `aion_sim` y pruebas en memoria de `#API` con mocks `#EXT`), versionables en Git y CI.
- [x] **9.3 Refactorización del Compilador e IR Intermedia (`aion-ir`):**
  - Dividir `crates/aion-checker/src/checker.rs` (~6,950 LOC) en módulos cohesivos (`expr`, `types`, `ui`, `layout`, `ext`, `security`, `flow`).
  - Introducir un crate `aion-ir` con representación intermedia normalizada (componentes `#CMP` expandidos, defaults aplicados, tokens `#THEME` resueltos, expresiones tipadas) compartida por `web_build`, `android`, `ios`, `desktop`, `embedded` y `sim` para eliminar deriva entre plataformas.
- [x] **9.4 Paridad de Targets, Tooling Humano (`aion lsp`) y Salud del Workspace:**
  - Ampliar `aion conformance` con pruebas de paridad exacta entre el intérprete (`aion run`) y el compilador AOT (`aion build server`) sobre HTTP/JSON/Protobuf.
  - Implementar servidor LSP ligero (`aion lsp`) reutilizando `aion-parser`, `aion-checker` y `aion_query` (diagnósticos inline, *go-to-definition* entre `#N_*`/`#S_*`/`#ACT_*`/`#E_*`, hover con tipos).
  - Agregar validación automática en CI para los crates excluidos del workspace (`aion-desktop-stub`, `aion-embedded-stub`, plugins `*-wasm`), sincronizar `aion_spec` / `SKILL.md` (incluyendo `aion/charts`) y limpiar el directorio legacy `AION/`.
- [x] **9.5 Corte de Versión `v0.2.0`:**
  - Actualizar la versión del toolchain de `0.1.0` → `0.2.0` en `Cargo.toml`, `crates/aion-desktop-stub/Cargo.toml`, `crates/aion-embedded-stub/Cargo.toml` y `.github/workflows/release-stubs.yml` (manteniendo `"0.1.0"` como versión inicial por defecto de proyectos de usuario nuevos).
  - Verificar `cargo test --workspace` y `aion conformance`, etiquetar `v0.2.0` y publicar los stubs precompilados `AIONBIN1` correspondientes en GitHub Releases.

---

## HITO 10: Motor UI de Alto Rendimiento (Web + Desktop 10k+ filas a 60 FPS) [COMPLETADO]
**Objetivo:** Eliminar la lentitud en Web y Desktop al manejar miles de cotizaciones o registros dinámicos mediante reactividad topológica, persistencia incremental, actualización quirúrgica de DOM/texto y reciclaje de filas en `LIST` virtualizada.

- [x] **10.1 Grafo topológico reactivo (`dirtySet`) para `#C_*`:**
  - Precalcular dependencias `#S_*` / `#C_*` → `#C_*` y orden topológico sin ciclos en JS (y mantener paridad con `aion-web-wasm`).
  - Recomputar únicamente el cono sucio una sola vez por lote de mutación (eliminando el bucle de hasta 8 pasadas cuando `#C_*` devuelve arrays/objetos nuevos como `FILTER`/`FILTER_CONTAINS`/`SORT_BY`).
- [x] **10.2 Persistencia incremental y asíncrona (`dirtyPersistSet` + debounce):**
  - Serializar en `localStorage` únicamente las señales `@persist` modificadas, con debounce de `150ms` y `flush` síncrono en `visibilitychange`/`pagehide`/`NAV`.
- [x] **10.3 `LIST` virtualizada con reciclaje de DOM (*Row Pooling*) y medición automática:**
  - Reutilizar nodos DOM por índice al hacer scroll (`DocumentFragment` + `rowCache` en lugar de `winEl.innerHTML = ''`).
  - Medir altura/ancho real de la fila si el template no declara `h`/`w` explícito en listas largas (`> 50` filas).
  - Corregir `#CMP_UiDataTable` en `stdlib/ui.aion` (`#N_tbl` sin `scroll:true`, `#N_body` con `h:0, grow:1`) para que los `LIST` hijos reciban altura acotada y virtualicen automáticamente.
  - Agregar advertencia estática `W_UNVIRTUALIZED_DYNAMIC_LIST` en `aion-checker` cuando un `LIST[bind:#S_*]` quede dentro de un contenedor padre con scroll sin altura fija (corregido también en `examples/task_tracker_v02.aion`).
- [x] **10.4 Renderizado incremental, foco preservado y `INP` con `debounce_ms`:**
  - Preservar el control con foco y la posición del cursor (`selectionStart`/`selectionEnd`) al re-renderizar, diffing de `textContent` en `[data-template]` y truncado de arrays grandes en el inspector `signals-view` de `aion web`.
  - Soportar `debounce_ms` opcional en `INP` (registrado en `aion_spec` y `SKILL.md`) para filtros de texto sobre miles de filas.
  - Cachear las opciones de `SEL` (`selOptionsCache`) para evitar reconstruir `<option>` innecesariamente.
- [x] **10.5 Verificación y benchmark de rendimiento:**
  - Tests automatizados en `aion-checker` (`W_UNVIRTUALIZED_DYNAMIC_LIST`), `aion-cli` (`UiDataTable`, `computedGraph`, `markDirtyPersist`, `flushPersisted`, `rowCache`, `selOptionsCache`, `focusSnapshot`, `debounce_ms`), suite `conformance` (13/13 en `sim`/`web`/`android`/`ios`) y benchmark JavaScriptCore con `10,000` cotizaciones.

---

## HITO 11: Desktop Profesional y Operación Empresarial [COMPLETADO]
- [x] **11.1 `aion/sqlite@1.0` paginado/indexado por IPC concurrente sin bloquear WebView:**
  - `query_page(sql, params, page, page_size) -> { rows, total, page, page_size, total_pages, has_more }` en `manifests/aion-sqlite-1.0.0.json`, `plugins/aion-ext-sqlite`, `aion-checker` (`E_DYNAMIC_SQL`), `desktop.rs` y `aion_sim`.
  - PRAGMAs automáticos (`WAL`, `synchronous=NORMAL`, `cache_size=-16000`, `temp_store=MEMORY`, `busy_timeout=5s`) y despacho IPC multi-hilo en `start_desktop_ipc`.
- [x] **11.2 Ampliación de `aion/desktop@1.0` (llavero SO e impresión nativa):**
  - `secret_set`, `secret_get`, `secret_del` (macOS Keychain `security`, Linux `secret-tool`, Windows DPAPI sin shell).
  - `list_printers` y `print_pdf` (validación estricta de ruta otorgada por diálogo) + mocks en `aion_sim` (`desktop_mocks.secrets`, `desktop_mocks.printers`, `desktop_printed_count`).
- [x] **11.3 Navegación por teclado en `LIST`/`UiDataTable`:**
  - `role="listbox"`, `tabIndex=0`, `ArrowDown`/`ArrowUp`/`Home`/`End`/`Enter` sincronizado con virtualización `rowCache` en Web y Desktop.
- [x] **11.4 Empaquetado nativo, instaladores, *drag & drop*, multi-ventana y `aion/updater@1.0`:**
  - Flags `--installer`, `--sign-identity`, `--bundle-id` en `aion build desktop` (macOS `.app` + `codesign` + `.dmg` vía `hdiutil`, Linux `.desktop` + `DEBIAN/control` + `dpkg-deb`, Windows Inno Setup `.iss` + `iscc` / `signtool`).
  - `WindowEvent::DroppedFile` en `desktop.rs` (concediendo la ruta en `granted_paths` y emitiendo `aion:file-drop`), `desk.open_window(title, route, w?, h?)` multi-ventana y manifiesto `manifests/aion-updater-1.0.0.json` + entrada `aion/updater` en `ext-registry.json`.

---

## HITO 12: Backend de Producción, SQL de Servidor y Streaming [COMPLETADO]
- [x] **12.1 Plugins `#EXT` SQL y Cloud:** manifiestos `manifests/aion-postgres-1.0.0.json`, `manifests/aion-redis-1.0.0.json` y `manifests/aion-s3-1.0.0.json` registrados en `ext-registry.json` (`scope: ["server"]`).
- [x] **12.2 Migraciones SQL deterministas desde `#M` (`aion migrate`):** `crates/aion-cli/src/migrate.rs` soporta `--dialect sqlite|postgres`, `--from <old.aion>` (diff aditivo `ALTER TABLE ... ADD COLUMN`) y `--out <file.sql>`.
- [x] **12.3 Streaming SSE (`stream:true`):** soporte `text/event-stream` en `#API` dentro de `aion-runtime-net` emitiendo eventos `data:` + `event: done`.
- [x] **12.4 Observabilidad:** endpoints nativos `/healthz`, `/readyz`, `/metrics` (Prometheus `text/plain; version=0.0.4`) con contadores `AtomicU64` lock-free y propagación `x-trace-id` / `traceparent` + `ctx.get("trace_id")`.

---

## HITO 13: Web de Escala, Rutas Tipadas, PWA y Accesibilidad [COMPLETADO]
- [x] **13.1 Enrutamiento URL hash + query params en `ROUTER`:** `aionApplyHashQueryParams()` sincroniza `#/<slug>?campo=valor` hacia señales `#S_*` tipadas en carga inicial, `popstate` y `hashchange`.
- [x] **13.2 PWA Offline-First e `IndexedDB`:** `apply_pwa_assets` auto-genera `manifest.webmanifest` y `sw.js` (cache-first para estáticos, network-first para HTML); `@persist` grande (>256 KB o `QuotaExceededError`) se guarda de forma asíncrona en `IndexedDB` (`aion_persist_db`).
- [x] **13.3 Accesibilidad (a11y) ARIA y *focus trap*:** `MODAL` (`role="dialog"`, `aria-modal="true"`, trap de `Tab`/`Shift+Tab`), `NAV` (`role="navigation"`), `SW` (`role="switch"`, `aria-checked`) y `LIST` (`role="listbox"`, `aria-selected`, flechas/`Enter`).

---

## HITO 14: Paridad Móvil (Android + iOS) y Hardware Nativo [COMPLETADO]
- [x] **14.1 Paridad iOS en manifiestos existentes:** agregados bloques `ios` (`AVFoundation` / `Vision` + `NSCameraUsageDescription`) en `manifests/aion-camera-1.0.0.json` y `manifests/aion-barcode-1.0.0.json`, con `targets: ["android", "ios"]` en `ext-registry.json`.
- [x] **14.2 Nuevos manifiestos `aion/device@1.0` y `aion/ble@1.0` (Android + iOS):** GPS (`get_location`), almacenamiento cifrado (`secure_set`/`secure_get`/`secure_del`), *Share Sheet* (`share`), háptico (`haptic`), `app_info` y Bluetooth LE (`scan`, `connect`, `read`, `write`, `disconnect`) con permisos `AndroidManifest.xml` e `Info.plist`.
- [x] **14.3 UX nativa móvil (`IME`, *Deep Links* y pila *Back*):** `android:windowSoftInputMode="adjustResize"`, `navHistory` + `onBackPressed()` y `handleDeepLink(Uri)` / `onNewIntent` en `android.rs`; `navHistory` + `goBack()`, `handleDeepLink(_ url: URL)` y `.onOpenURL` en `ios.rs`.

---

## Hito 15: Robótica Industrial y Hard Real-Time v2 (`#JOB:RT` Stateful & Lock-Free) `[COMPLETADO]`
- [x] **15.1 Estado persistente *zero-heap* y reloj de ciclo en `#JOB:RT`:** Permitir leer y mutar señales `#S_*` *zero-heap* (`i32`, `i64`, `u64`, `f64`, `bool`, `#E_*` y `#M_*` de campos fijos; rechazando `str`/`list`/`map`/`bytes` con `E_RT_HEAP_ALLOC`) dentro de `#JOB:RT`; exponer `ctx.tick() -> i64`, `ctx.dt_s() -> f64` y `ctx.overruns() -> i32`; compilar `#S_*` referenciadas a variables `static` C99 en `rt_build.rs` y persistir estado entre ticks en `sim.rs`.
- [x] **15.2 Memoria compartida *Lock-Free* (Seqlock) HMI ↔ `#JOB:RT`:** Generar struct POSIX `shm_open` (`AionRtSharedMem`) con *seqlock* atómico (`__atomic_load_n`/`__atomic_store_n`, cero mutexes) en `rt_build.rs` (`linux-rt`) para sincronizar *setpoints* `#S_*` y publicar telemetría RT (`min_us`, `avg_us`, `max_us`, `overruns`, `tick`); actualizar `examples/scara_teach_pendant.aion` con `#S_pid_q1:#M_PidState` y `ctx.dt_s()`.
- [x] **15.3 Política de fallos industrial, Watchdog OS y C99 *zero-warnings*:** Prop `max_misses:i32` en `#JOB:RT` (default `1`, dispara `on_fault` solo al alcanzar misses consecutivos), *feed* de `/dev/watchdog` (`WDIOC_KEEPALIVE`) en Linux y hook `wdt_feed` en Zephyr, y eliminación de los 5 warnings `-Wall -Wextra` en C99 generado.

---

## Hito 16: Robótica Avanzada — Cinemática 6-GDL, Dinámica, Odometría y Ecosistema `[COMPLETADO]`
- [x] **16.1 Expansión de `stdlib/robotics.aion` (100% *zero-heap*):** Multiplicación/normalización/SLERP de cuaterniones (`#FN_quat_mul`, `#FN_quat_norm`, `#FN_quat_slerp`, `#FN_quat_to_euler`), cinemática diferencial/omnidireccional (`#FN_diff_drive_ik`/`fk`, `#FN_mecanum_ik`), filtro de Kalman 1D (`#FN_kalman_1d_step`), perfil trapezoidal de velocidad (`#FN_traj_trapezoid`) y límites suaves por eje (`#FN_joint_limit_clamp`).
- [x] **16.2 Drivers C industriales listos para producción:** Endurecimiento de `dist/aion-ext-can` (CANopen CiA 402 + *heartbeat* + *fault reset*), `dist/aion-ext-ros2` (soporte `rclc` Micro-ROS / DDS), y nuevo `dist/aion-ext-ethercat` (`aion/ethercat@1.0`, PDO cíclico).
- [x] **16.3 Simulación *Hardware-in-the-Loop* (HIL) y *Jitter Benchmark*:** Inyección determinista de lecturas/latencia en `aion sim` con verificación de invariantes físicas (`rt_overruns`, convergencia PID) y comando `aion rt bench` para histogramas reales de jitter (`p50`/`p99`/`max` µs).

---

## Hito 17: Refactoring Arquitectónico y Ergonomía del Compilador `[COMPLETADO]`
- [x] **17.1 Extracción de plantillas embebidas:** Extracción de plantillas a `crates/aion-cli/src/templates/` (`web_shell.html`, `MainActivity.java.tmpl`, `AionApp.swift`) vía `include_str!`, reduciendo `web.rs` (3,391 → 522 líneas), `android.rs` (5,780 → 1,060 líneas) e `ios.rs` (4,906 → 1,246 líneas). *(Nota: la lógica Rust monolítica de `web_build.rs`, `server_build.rs` y `lib.rs` queda planificada para Hito 19).*
- [x] **17.2 Extracción compartida de generadores y templates:** Nuevo módulo `crates/aion-cli/src/codegen_util.rs` unificando `extract_srv_port`, `sanitize_c_ident`, `xml_escape` y `copy_dir_recursive` entre `web.rs`, `android.rs`, `ios.rs` y `rt_build.rs`.
- [x] **17.3 Benchmarks de regresión continua:** Workflow GitHub Actions `.github/workflows/ci.yml` ejecutando `cargo test --workspace`, verificación de ejemplos, compilación RT C99 (`-Wall -Wextra -Werror`) y `aion rt bench`.

---

## Hito 18: Honestidad RT — Seqlock SPSC Bidireccional, Jitter Real y Watchdog Seguro `[COMPLETADO]`
- [x] **18.1 Seqlock SPSC por job + canal bidireccional HMI ↔ RT:** Un segmento POSIX SHM independiente por `#JOB:RT` (`/aion_rt_<proj>_<job>`) garantizando un único escritor por seqlock (`telem` escrito solo por RT, `cmd` escrito solo por HMI y leído *lock-free* al inicio de cada tick RT), con header público `aion_rt_shm.h`.
- [x] **18.2 Jitter real de despertar en `aion rt bench`:** Ejecutar el ciclo real con `clock_nanosleep` / `nanosleep` y medir por separado tiempo de cómputo (`exec_min/p50/p99/max_us`) y latencia real de despertar del planificador (`jitter_min/p50/p99/max_us`).
- [x] **18.3 Watchdog seguro (dueño único + Magic Close `'V'` + Zephyr real):** Apertura única de `/dev/watchdog` en `main()` supervisando heartbeats atómicos de todos los `#JOB:RT`, cierre seguro escribiendo `'V'` (Magic Close) en `SIGINT`/`SIGTERM`, e implementación real de `wdt_install_timeout`/`wdt_setup`/`wdt_feed` en Zephyr.
- [x] **18.4 Verificación local de todos los comandos de CI:** Probar localmente cada comando de `.github/workflows/ci.yml` contra el binario real compilado.

---

## Hito 19: Monitor RT en Vivo, Modularización Lógica Real y Benchmark UI 10k+ `[COMPLETADO]`
- [x] **19.1 `aion rt monitor` sobre POSIX SHM real:** Comando CLI `aion rt monitor <file.aion> [--job #JOB] [--samples N] [--interval-ms M]` que lee telemetría *lock-free* desde el segmento POSIX SHM vivo (`/aion_rt_<proj>_<job>` con fallback `/tmp` en macOS/contenedores) usando `aion_rt_shm.h`, verificado E2E contra el binario RT en ejecución.
- [x] **19.2 Modularización lógica real de `web_build.rs`, `server_build.rs` y `lib.rs`:** `lib.rs` reducido de 3,910 → 647 líneas (`lib_tests.rs`), `web_build.rs` (7,592 líneas) dividido en `web_build/{mod.rs, wasm_html.rs, prod_html.rs, pwa.rs}` y `server_build.rs` dividido en `server_build/{mod.rs, tests.rs}`.
- [x] **19.3 Benchmark real de UI 10,000+ filas en JavaScriptCore (motor WKWebView):** Test automatizado `ui_10k_rows_virtualization_and_reactive_perf_benchmark` midiendo 10,000 filas reales: render inicial **3 ms**, actualización reactiva **< 1 ms**, 50 saltos de *scroll* en **9 ms** (0.18 ms/scroll) y solo **62–71 nodos DOM montados** (reducción >99.7%).

---

## Hito 20: Puente Vivo HMI ↔ `#JOB:RT` y Protocolos Robóticos Reales `[COMPLETADO]`
- [x] **20.1 `aion rt set` + Puente vivo Web/Desktop ↔ SHM:** Comando `aion rt set <file.aion> #S_x=val ...` escribiendo *lock-free* en `AionRtCmd` (`aion_rt_shm_write_cmd`) y endpoint `/__aion/rt_shm` en `web.rs` para sincronizar *setpoints* y telemetría en vivo; verificado E2E con 2 procesos reales.
- [x] **20.2 MAVLink v2 real (CRC X.25 + RX no bloqueante) y máquina de estados CiA 402:** Implementar CRC-16/MCRF4XX + `CRC_EXTRA` oficial y decodificador RX `MSG_DONTWAIT` en `dist/aion-ext-mavlink/c/aion_ext_mavlink.c`, más transición completa CiA 402 en `dist/aion-ext-can/c/aion_ext_can.c`, verificado con test C99 compilado con `-Werror`.

---

## Hito 21: Ecosistema `#EXT` Backend en Repositorios Independientes (`ext-registry.json`) `[COMPLETADO]`
- [x] **21.1 Repositorios independientes + registro en `ext-registry.json`:** Creados, probados con `cargo test` y publicados en GitHub (`v1.0.0`) bajo `GrupoEHO`: `aion-ext-postgres` (`tokio-postgres`, traducción `?` → `$N`, `query_page`, transacciones), `aion-ext-redis` (RESP2 nativo sobre `tokio::net::TcpStream`, sin dependencias C) y `aion-ext-s3` (AWS SigV4 HMAC-SHA256 + URLs prefirmadas + ListObjectsV2 XML).

---

## Hito 22: Ecosistema `#EXT` Móvil/Desktop en Repositorios Independientes (`ext-registry.json`) `[COMPLETADO]`
- [x] **22.1 Repositorios independientes + registro en `ext-registry.json`:** Creados, validados y publicados en GitHub (`v1.0.0`) bajo `GrupoEHO`: `aion-ext-device` (Web + Android Java + iOS Swift: GPS, Keychain/storage, Share Sheet, háptica), `aion-ext-ble` (Web Bluetooth + Android `BluetoothLeScanner`/`BluetoothGatt` + iOS `CoreBluetooth`) y `aion-ext-updater` (Rust nativo con SemVer + verificación SHA-256 atómica y `cargo test` en verde).

---

## Hito 23: Modularización Final de `server_build` y `desktop.rs` `[COMPLETADO]`
- [x] **23.1 Dividir `server_build/mod.rs`:** Separado en `server_build/mod.rs` (2,307 líneas, emisor AST/handlers), `server_build/analysis.rs` (599 líneas, escaneo estático y `Cargo.toml`), `server_build/bundle.rs` (2,143 líneas, ensamblado de servidor y runtime) y `server_build/tests.rs` (225 líneas).
- [x] **23.2 Dividir `desktop.rs`:** Separado en `desktop/mod.rs` (907 líneas), `desktop/ipc.rs` (1,158 líneas, puente IPC nativo), `desktop/packaging.rs` (419 líneas, `.app`/`.icns`/`.dmg`/`.deb`/Inno `.iss`) y `desktop/tests.rs` (664 líneas), reutilizando `codegen_util::xml_escape`.

---

## Hito 24: Unificación del Runtime Web (Fuente Única de Verdad JS) `[COMPLETADO]`
- [x] **24.1 Núcleo JS/CSS compartido en `crates/aion-cli/src/templates/web_runtime/`:** Lógica común extraída a `core.js`, `core.css` y `ext_runtime.js` (embebidos vía `include_str!`), reduciendo `prod_html.rs`, `wasm_html.rs` y `web_shell.html` a adaptadores delgados (`adapter_prod.js`, `adapter_wasm.js`, `adapter_dev.js`).
- [x] **24.2 Externalización y caché en `aion build web`:** Emisión de `aion_runtime.js` (con strip ligero seguro en `--release`) y `aion_runtime.css` referenciados con `?v={cache_tag}`, precacheados en `sw.js` (`pwa.rs`), embebidos y servidos por `desktop/mod.rs`, y verificados por `web_runtime_single_source_of_truth_parity`.

---

## Hito 25: Reconciliador Incremental de DOM (Cero `stage.innerHTML = ''`) `[COMPLETADO]`
- [x] **25.1 Grafo de suscripciones `#S*` / `#C*` → `#N*`:** `aionCollectSigRefs` (con soporte para IDs con y sin guion bajo como `#S0`/`#C0` excluyendo `#CFG`/`#CMP`) y `ensureNodeDependencyGraph` precalculan qué nodos UI dependen de cada señal incluyendo dependencias computadas transitivas.
- [x] **25.2 Reconciliación quirúrgica por `NodeId` (`mountedNodes`):** Actualización *in-place* de atributos, estilos, `textContent`, `INP`, `SEL`, `SW`, `PROG`, `RING`, `IMG`, `ICON`, `CANVAS` y `LIST`, más montaje/desmontaje quirúrgico de subárboles al alternar `visible:` o `MODAL[open:]` sin ejecutar `stage.innerHTML = ''`.
- [x] **25.3 Verificación en JavaScriptCore:** Tests automatizados confirmando identidad DOM de hermanos (`nodeA === nodeA_after`), foco intacto en `INP`, alternancia quirúrgica de `visible:`/`MODAL`, soporte `#S0`/`#C0` y benchmark de 10,000 filas (< 1 ms por actualización reactiva).

---

## Hito 26: Layout Fluido CSS Nativo en Web y Desktop `[COMPLETADO]`
- [x] **26.1 Motor CSS Flex/Grid directo desde `aion-ir`:** `ROOT`, `FLEX`, `LIST`, `NAV`, `ROUTER` y `MODAL` renderizan con CSS Flexbox/Grid nativo (`display: flex|grid`, `gap`, `padding`, `flex-grow`, `min-width: 0`, `max-width`, `cols_mobile|tablet|desktop`, `dir_mobile|tablet|desktop`) sin escalado rígido `sx`/`sy`; `taffy` permanece intacto en `aion-checker` y `aion preview`.
- [x] **26.2 Posicionamiento explícito y `CANVAS` HiDPI:** Insets explícitos (`top`, `right`, `bottom`, `left`, `z`) usan `position: absolute` únicamente cuando el nodo los declara, y `CANVAS` se redimensiona de forma reactiva vía `ResizeObserver`.
- [x] **26.3 Verificación multi-viewport:** `fluid_css_layout_multi_viewport_examples` valida `examples/task_tracker_v02.aion`, `examples/ui_advanced_v02.aion` y `examples/ui_kit_showcase.aion` en `360x800`, `768x1024`, `1024x768`, `1440x900` y `2560x1440`.

---

## Hito 27: Accesibilidad Semántica (WCAG AA), i18n y Enrutamiento Web Limpio `[COMPLETADO]`
- [x] **27.1 Semántica HTML y props opcionales:** Soporte validado en `aion-checker` y `aion_spec` para `role:h1|h2|h3|h4|p|label` y `for:#N_id` en `TXT`, `alt:str` en `IMG`, `aria_label:str` en `BTN`/`INP`/`SEL`/`SW`, advertencia no bloqueante `W_A11Y_MISSING_ALT`, y enlace automático `<label for>` en `UiTextField`, `UiDateField` y `UiDropdown`.
- [x] **27.2 i18n base:** Lectura de `lang` (default `"en"`) para `<html lang="...">` y diccionario `[i18n]` en `aion.toml` (`aionT(...)`) eliminando textos hardcodeados en `core.js` (`SEL` searchable) y `ext_runtime.js`.
- [x] **27.3 Enrutamiento History API opt-in y `<title>` dinámico:** Soporte `routing = "hash" | "history"` en `aion.toml` con sincronización de query params y `document.title` dinámico usando `FLEX[title:"..."]` (fallback a `aionScreenSlug`).

---

## Hito 28: Endurecimiento Móvil (Android + iOS) y Observabilidad Frontend `[COMPLETADO]`
- [x] **28.1 Seguridad de transporte en Release:** `android.rs` emite `android:usesCleartextTraffic="false"` en `--release` (manteniendo `true` solo en `--debug`, `dev_server_url` o loopback/`10.0.2.2`); `ios.rs` omite `NSAllowsArbitraryLoads` en `--release` usando `NSAllowsLocalNetworking`.
- [x] **28.2 Trazabilidad de errores:** Tabla `sourceMap` (`node_id -> line`) y hook global `aionReportError` (`window.__aionLastError` / `window.onaionerror`) reportando `node_id`, `event`, `action` y línea fuente.
- [x] **28.3 Validación de producción y paridad de spec:** Sincronizados `UiCenteredView`, `UiSectionCard`, `UiFormRow` y `UiModalForm` en `STD_UI_COMPONENTS` (`spec.rs`); `cargo test --workspace`, `aion conformance` en los 4 targets (`sim`, `web`, `android`, `ios`) y builds `--release` de `web`, `desktop`, `android` e `ios` verificados en verde.

---

## Hito 29: Listas Virtualizadas y Reactividad Granular Móvil `[COMPLETADO]`
- [x] **29.1 `LIST` diffed/reciclable en Android (`MainActivity.java.tmpl`):** Reemplazado `ll.removeAllViews()` destructivo por `rowViewCache` + `rowDataCache` + `aionItemStableKey(...)`; cambios en señales no relacionadas mantienen intactas las filas, el *scroll* y el foco.
- [x] **29.2 Grafo topológico de `#C_*` (Android & iOS):** Sustituido el recálculo ciego de 8 pasadas por evaluación topológica (`buildComputedGraph` / `computedTopoOrder` / `dirtyComputed` / `markSignalDirty`) en ambos templates.
- [x] **29.3 Suscripciones granulares e IDs estables en iOS (`AionApp.swift`):** Eliminado `@Published var signals` global en favor de `PassthroughSubject<Void, Never>` por señal (`signalPublisher(for:)` / `notifySignalChanged`), y reemplazado `id: \.offset` en `LazyVStack`/`LazyHStack` por `itemStableKey(_:index:)`.
- [x] **29.4 Persistencia `@persist` con dirty-tracking + debounce (250 ms):** `markDirtyPersist` + `flushPersistedSignals` implementados sobre `SharedPreferences` (Android, con *flush* en `onDestroy`) y `UserDefaults` (iOS, con `DispatchWorkItem` cancelable).

---

## Hito 30: Layout Nativo Fluido Móvil (Fin del Escalado Rígido `scaleX`/`scaleY`) `[COMPLETADO]`
- [x] **30.1 Android fluido (`MainActivity.java.tmpl`):** Orientación nativa `LinearLayout` en contenedores `FLEX`, respeto de `WindowInsets`, tablets y orientación horizontal, manteniendo posicionamiento absoluto únicamente para *overlays*/`MODAL`.
- [x] **30.2 iOS fluido (`AionApp.swift`):** `AionStageView` migrado a `AionFluidNodeView` con contenedores SwiftUI nativos (`VStack`, `HStack`, `ScrollView` incluyendo `FLEX[scroll:true]`, y `ZStack` solo para `MODAL`/overlays), respetando `SafeArea`, iPad y modo horizontal.

---

## Hito 31: Accesibilidad (a11y), i18n y Correcciones para Tiendas Móviles `[COMPLETADO]`
- [x] **31.1 Accesibilidad nativa:** `aria_label`/`alt` → `setContentDescription` (Android) / `.accessibilityLabel` (iOS); `role:h1|h2|h3|h4` → `setAccessibilityHeading(true)` (API 28+) / `.accessibilityAddTraits(.isHeader)`; `for` → `setLabelFor` (Android).
- [x] **31.2 Diccionario `[i18n]` (`aionT`):** Propagación de `lang` e `i18n` desde `aion.toml` en `android.rs` e `ios.rs`; eliminados todos los textos hardcodeados en español (`"Buscar..."`, `"Cerrar"`, `"Cargando..."`, `"Guardado: "`, `"Error al guardar archivo"`) en ambos runtimes.
- [x] **31.3 Caché de `IMG` en Android:** `LruCache<String, Bitmap>` + caché en disco (`getCacheDir()/aion_img_cache/`) + *downsampling* en 2 pasadas (`calculateInSampleSize` / `inSampleSize`).
- [x] **31.4 Navegación atrás Android API 33+:** `registerBackDispatcher()` usando `OnBackInvokedDispatcher` (`targetSdk = 36`), preservando `@SuppressWarnings("deprecation") onBackPressed()` para API < 33.
- [x] **31.5 `on_401` asíncrono en iOS:** Corregida la condición de carrera en `performTask` añadiendo `onComplete: (() -> Void)?` a `runActionChain` para esperar la cadena completa de *refresh* de token antes de reintentar.
- [x] **31.6 Share Sheet en `aionSaveBlob`:** Android API 29+ guarda en `MediaStore.Downloads` y abre `Intent.ACTION_SEND`; iOS presenta `UIActivityViewController` (con ancla popover para iPad).

---

## Hito 32: Paridad DX (`aion dev ios`) y Verificación Integral `[COMPLETADO]`
- [x] **32.1 `aion dev ios` con Hot Reload por polling HTTP:** Nuevo módulo `crates/aion-cli/src/ios_dev.rs` (`/__aion/dev/poll?since=` + `/__aion/dev/bundle.json`) conectado en `main.rs`, con `startDevHotReload()` en `AionApp.swift` y `dev_server_url` en `IosBuildOptions`.
- [x] **32.2 Pruebas y paridad:** Añadido `mobile_hitos_29_32_android_and_ios_hardening_parity` en `lib_tests.rs`, `swiftc -parse` verificado en `AionApp.swift`, `cargo test --workspace` y `aion conformance --targets sim,web,android,ios` en verde.

---

## Hito 33: Selectores de Fecha Material/Nativos (`INP[type:date]`) y `PARSE_DATE` `[COMPLETADO]`
- [x] **33.1 Propiedades estáticas y `PARSE_DATE`:** Extendido `INP` (sin romper las 16 primitivas congeladas) con `format`, `display_format`, `locale`, `first_day` (`0|1`), `min`/`max` dinámicos (`#S_*`/`#C_*` o literal), `clearable`, `disabled` (en todo `INP`) y `picker_mode` (`calendar|native`), más `PARSE_DATE(value, fmt?) -> ts` en `aion/std` (devuelve `0` en entradas vacías o inválidas) y `#CMP_UiDateField` actualizado en `stdlib/ui.aion`.
- [x] **33.2 UI Multiplataforma:** Calendario modal/popover estilo Flutter/Material en Web/Desktop (`core.js`/`core.css`) sincronizado con `#THEME` (`color-scheme`, `accent`, modo año, teclado, Hoy/Limpiar/Cancelar/Aceptar, sentinel `"01/01/1970"` y `showPicker()` en modo `native`); `DatePickerDialog` nativo en Android (`MainActivity.java.tmpl`); y `UIDatePicker` `.graphical` en sheet modal en iOS (`AionApp.swift`).
- [x] **33.3 Simulación y verificación:** Validación de `format`, `min`/`max`, limpieza con `""` y `disabled` en `aion_sim` y `#TEST:UI`, actualización de `aion_spec` y docs, y test integral `date_picker_inp_std_parse_date_ui_kit_sim_and_layout` con 0 fallos en `cargo test --workspace`.

---

## Hito 34: Correcciones de Producción en `LIST`, `BTN`, `FLEX` y `#CMP_*` `[COMPLETADO]`
- [x] **34.1 `IMG` dentro de `LIST` (`renderDynamicNode`):** Rama `IMG` con interpolación de `src`/`alt` vía `itemCtx`, `w`/`h`/`max_w`/`r`/`fit`/`flexShrink`/`grow`, `visible:item.*`/`visible:!item.*`, `@tap`, `tooltip` y ocultado limpio en `src` vacío o `onerror`; paridad en `mountSingleNode` y `aionPatchNodeInPlace`.
- [x] **34.2 `BTN` intrínseco (`width: auto`) sin `w:` explícito:** En `core.js` (layout principal y `renderDynamicNode`) y en Taffy (`crates/aion-runtime-ui/src/layout.rs`, con `padding` desde `pad_x`/`pad_y`), eliminando el ancho fijo de `120px`/`90px`, el desbordamiento de texto/iconos y falsos `E_UI_OVERFLOW`.
- [x] **34.3 `FLEX` responsive en `renderDynamicNode`:** Helper compartido `applyResponsiveFlexLayout(el, u, viewportW)` reutilizado por `applyFlowContainerStyle` y `renderDynamicNode` para `cols_*` (CSS Grid), `dir_*`, `wrap` y `pad_*`.
- [x] **34.4 Interpolación de `Expr::Member` en `#CMP_*`:** Eliminado `format!("{e:?}")` en `crates/aion-ast/src/lower.rs`; los parámetros `item.<campo>`, rutas anidadas, `#S_*.<campo>` y llamadas simples se expanden correctamente en templates de texto y `UiArg::Str` (expresiones complejas no soportadas emiten `E_UNSUPPORTED_CMP_TEMPLATE_EXPR`). Documentado en `aion_spec` y `.agents/skills/aion-language/references/ui_and_state.md`.
- [x] **34.5 Verificación:** Pruebas `cmp_template_tests` (`aion-ast`) y `prod_fixes_img_in_list_btn_auto_width_flex_grid_and_cmp_member_interp` (`aion-cli`, con ejecución real en Node.js), `cargo test --workspace` en verde y binario release recompilado e instalado en `/opt/homebrew/bin/aion`.

---

## Hito 35: Endurecimiento de Seguridad y Robustez del Compilador/Runtime `[COMPLETADO]`
- [x] **35.1 Seguridad Desktop, Android y Stubs:** Token IPC de escritorio generado con 256 bits de entropía CSPRNG (`getrandom`) y recuperación segura en `dispatch_offline`; firma de release Android por variables de entorno (`AION_KEYSTORE_PASS`/`AION_KEY_PASS`) sin contraseñas en texto plano en `build.gradle.kts`; verificación SHA-256 *fail-closed* de *stubs* descargados (`SHA256SUMS`, opt-out explícito `AION_ALLOW_UNVERIFIED_STUB=1`).
- [x] **35.2 Paridad AOT `aion/crypto`, Jail `aion/fs` y `ERR` en `#FN`:** Implementadas las 9 funciones de `aion/crypto` en `aion build server --codegen-rust`; jail por defecto en `aion/fs` del servidor (`AION_FS_ROOT` o `current_dir`, opt-out `AION_FS_ALLOW_UNJAILED=1`); propagación de `ERR(...)` dentro de `#FN` mediante `AionResult<T>` y `?` sin `panic!`.
- [x] **35.3 Estabilidad y Conformance:** Eliminados los `.unwrap()` en código de producción de `web.rs`, `ios_dev.rs`, `aion-runtime-net/src/bundle.rs` y `main.rs`; shims headless de `conformance.rs` actualizados para Android/iOS y documentación sincronizada.

