> **Idioma:** [English](./README.en.md) | **Español**

<p align="center"><img src="./assets/aion-logo.jpg" alt="AION" width="200"></p>

# AION (AI-Oriented Native Full-Stack Language)

## ¿Qué es AION?

**AION** es un lenguaje de programación full-stack nativo —con compilador, verificador estático, runtimes de backend/UI y servidor MCP escritos en **Rust**— diseñado **exclusivamente para ser escrito, parcheado y mantenido por agentes de IA (LLMs)**.

En AION, un solo archivo `.aion` describe el backend (servidor HTTP/Protobuf, middlewares, funciones, tareas programadas y lazos de tiempo real `#JOB:RT`, modelos de datos `#M`, enums `#E`, endpoints e integraciones externas) y el frontend reactivo (estado `#S`, señales computadas `#C`, acciones parametrizadas `#ACT`, temas `#THEME`, tests nativos `#TEST`, componentes planos `#CMP` y las 16 primitivas congeladas de `aion-ui` en sintaxis canónica `clave:valor`) usando un **grafo plano de nodos** (`#CFG`, `#EXT`, `#USE`, `#SRV`, `#MW`, `#E`, `#M`, `#API`, `#FN`, `#JOB`, `#TASK`, `#THEME`, `#TEST`, `#S`, `#C`, `#ACT`, `#CMP`, `#N`).

---

## ¿Por qué se hace AION?

Los stacks tradicionales (por ejemplo, **Flutter + Go** o **React + Node**) fueron diseñados para humanos, pero introducen fricción constante cuando el desarrollo es liderado por agentes de IA:

1. **Anidamiento profundo vs. Grafo Plano:** En UIs declarativas tradicionales, modificar un botón implica reescribir bloques profundamente anidados donde los LLMs pierden contexto o rompen llaves/paréntesis. En AION **no existe el anidamiento**: cada elemento es un nodo plano identificado por `#ID` que puede modificarse con parches diferenciales atómicos (`ADD`, `PATCH`, `DEL`).
2. **Deriva entre Backend y Frontend:** Mantener structs en Go, archivos `.proto` y modelos en Dart duplica esfuerzo y genera incompatibilidades. En AION, un nodo `#M` es la **única fuente de verdad** para backend, Protobuf y frontend.
3. **Alucinaciones de librerías externas:** Los LLMs suelen inventar métodos o firmas inexistentes de SDKs de terceros. En AION, las integraciones (`MongoDB`, `Firebase Auth`, etc.) viven desacopladas como módulos `#EXT` con un **manifiesto de contrato ABI v1**; el compilador rechaza cualquier llamada inválida devolviendo la firma exacta esperada en JSON.
4. **Errores silenciosos y layouts rotos:** AION obliga en tiempo de compilación a declarar manejadores `@err` en toda llamada `#API` desde la UI y calcula el layout Flexbox con `taffy` antes de ejecutar para detectar desbordamientos (`E_UI_OVERFLOW`) en móvil (`390×844`) y desktop (`1440×900`).
5. **Compilador orientado a agentes:** Todo error léxico, de sintaxis, tipos, contratos `#EXT` o layout se emite en **JSON estructurado** con `fix_hint` accionable para que el agente se autocorrija en un ciclo cerrado vía MCP.

---

## ¿Cuál es su intención?

El objetivo de AION es convertirse en una **plataforma full-stack de alto rendimiento gobernada por agentes de IA**, capaz de:
- Sustituir progresivamente stacks multiproyecto complejos (como aplicaciones empresariales en producción de cientos de miles de líneas en **Flutter + Go**) mediante migraciones incrementales por *vertical slices*.
- Reducir drásticamente el consumo de tokens, el *boilerplate* (proyectos canónicos de 3 archivos: `aion.toml`, `app.aion`, `AGENTS.md`) y los errores en producción gracias a verificación estática estricta.
- Permitir que cualquier agente (en Antigravity u otro cliente MCP) cree, valide, parche y pruebe aplicaciones completas de punta a punta de forma autónoma.

---

## ¿Dónde está parado hoy? (Estado Actual — AI-First Full-Stack)

Las **Fases A, B y C** de [DESIGN_GUIDELINES.md](./DESIGN_GUIDELINES.md) y los hitos fundacionales de [roadmap.md](./roadmap.md) están completados y validados por pruebas automatizadas (`cargo test --workspace`), la suite de conformidad multiplataforma (`aion conformance`) y el benchmark ciego de 6 apps frente a React+TS y Flutter:

| Área | Estado Actual | Próxima Evolución |
| :--- | :--- | :--- |
| **Lenguaje, Parser, AST e IR** | Completo (`v0.2.0`): grafo plano (`#CFG`, `#EXT`, `#USE`, `#SRV:HTTP/REMOTE`, `#MW`, `#E`, `#M` con restricciones/defaults, `#API`, `#FN`, `#JOB:CRON/EVERY/RT`, `#TASK`, `#THEME`, `#TEST:UI/API`, `#S`, `#C`, `#ACT` parametrizadas, `#CMP`, `#N`), `opt<T>` + `??`, sintaxis canónica `clave:valor`, IR compartida (`aion-ir`), *unparser* (`aion fmt --write`), parches transaccionales (`UPSERT`/`SET_PROP`/`APPEND_EVENT`/`DEL`), helpers declarativos (`UPDATE_WHERE`/`REMOVE_WHERE`/`FILTER`/`SORT_BY`), `SWIPE` en `LIST` y modularidad multi-archivo 1:1. | Macros de migración y mejoras ergonómicas de refactorización multi-archivo. |
| **Verificador (`aion-checker`)** | Arquitectura modular (`types_and_cycles`, `expr`, `backend`, `ui`, `layout_and_security`): tipos estrictos (`bool` sin coerción, `#E`, `opt<T>`), ciclos (`E_CIRCULAR_REF`), contratos `#EXT`, `@err` obligatorio, `@sensitive`/`@persist`, validación de `CANVAS`, accesibilidad (`role`, `alt`, `aria_label`, `W_A11Y_MISSING_ALT`), reglas estáticas Hard Real-Time (`E_RT_HEAP_ALLOC`, `E_RT_BLOCKING_CALL`, `E_RT_UNBOUNDED_LOOP`, `E_RT_MISSING_FAULT_HANDLER`), seguridad (`E_DYNAMIC_SQL` incluyendo `query_page`, `W_CFG_EXPOSURE`), controles `#SRV` (`cors`, `rate_limit`, `max_body`, `timeout_ms`), *overflow* de layout (`E_UI_OVERFLOW`), `W_UNVIRTUALIZED_DYNAMIC_LIST` y `suggested_patch` con `aion check --fix` / `aion_autofix`. | Lint de prefijo modular y análisis estático adicional para targets embebidos. |
| **Backend (`aion-runtime-net` + AOT + RT)** | Servidor HTTP `axum` + `tokio`, middlewares `#MW`, funciones `#FN`, control de flujo (`if`/`else`, `for`, `let mut`), jobs `#JOB` (`CRON`/`EVERY`/`RT`), tareas `#TASK` CLI, Protobuf binario dinámico (`prost-reflect`), fallback JSON, `/__aion/schema.proto`, `/healthz`, `/readyz`, `/metrics` (Prometheus), propagación `x-trace-id` (`ctx.get("trace_id")`), streaming SSE (`stream:true` en `#API`), migraciones SQL desde `#M` (`aion migrate`), compilador AOT `aion build server` (Rust/Axum), propagación controlada de `ERR(...)` en `#FN` (`AionResult`), empaquetado *standalone* `AIONBIN1` (con verificación SHA-256 fail-closed en *stubs* descargados) y generador C99 zero-heap `aion build rt` (`linux-rt` PREEMPT_RT / `zephyr`). | WebSockets nativos en servidor y exportación OTLP. |
| **Plugins `#EXT`** | ABI v1 + 4 primitivas locales (`http` con protección SSRF, `fs` con jail por defecto en servidor vía `AION_FS_ROOT`/cwd, `crypto` completo en runtime y AOT, `sqlite` nativo con WAL y `query_page`) + `aion/offline@1.0` integrado (caché multi-empresa por `cid`, `is_online` y cola FIFO `queue_push`/`queue_drain` en Web `localStorage`+`IndexedDB`, Desktop IPC JSON atómico, Android `SharedPreferences`+`ConnectivityManager`, iOS `UserDefaults`+`URLSession` y `aion_sim`) + plugins WebAssembly (`.wasm` con *fuel*, capacidades y *pooling* de instancias), `aion.lock` con pinning SHA-256, `aion/firebase-analytics@1.0` (SDK nativo Android con BoM/`google-services`/flag `collect_ad_id`, SPM `FirebaseAnalytics` en iOS, GA4 Measurement Protocol/JS SDK en Web/Desktop y no-op determinista en `aion_sim`), `aion/pdf@1.2` (PDF corporativo/CFDI 4.0 con QR vectorial nativo `qr`/`qr_panel`, logos PNG/JPEG y tarjetas redondeadas), `aion/desktop` (diálogos, ventana, Keychain/DPAPI, impresión PDF, multi-ventana, *drag & drop*), `aion/updater`, `aion/postgres`, `aion/redis`, `aion/s3`, `aion/device` (GPS, almacenamiento cifrado, Share Sheet, háptico), `aion/ble`, `aion/biometrics`, `aion/charts`, `aion/camera`/`aion/barcode` (Android + iOS), `aion/esp32-*`, robótica C (`aion/can`, `aion/mavlink`, `aion/ros2`) y carga vía `aion ext install/sync` (GitHub sin servidor central). | Registro descentralizado de recetas verificadas y más plugins nativos de hardware. |
| **UI (`aion-runtime-ui` + `aion/ui` + Stdlib)** | 16 primitivas congeladas, runtime web unificado en `templates/web_runtime/` (externalizado como `aion_runtime.js` + `aion_runtime.css` cacheables con `?v=` y precacheados en `sw.js`), reconciliador incremental de DOM (`mountedNodes`, soporte `#S0`/`#C0` y montaje/desmontaje quirúrgico de `visible:`/`MODAL` sin `stage.innerHTML = ''`), layout fluido nativo (CSS Flex/Grid en Web/Desktop con `CANVAS` HiDPI vía `ResizeObserver`; `LinearLayout` en Android y `VStack`/`HStack`/`ScrollView` en iOS), `LIST` reciclada/diffed con claves estables (Android `rowViewCache`, iOS `itemStableKey` + `Combine` granular) y reordenamiento nativo por drag-and-drop en Web/Desktop (`reorderable:true`, `drag_handle:true`, `@reorder`), grafo topológico `#C_*` y `@persist` con dirty-tracking + debounce (250 ms) en Web/Android/iOS, `INP[debounce_ms]` y `INP[type:date]` (selector de fecha Material/nativo con `format`/`display_format`, `locale`, `first_day`, `min`/`max`, `clearable`, `disabled`, `picker_mode`, `UiDateField` y `PARSE_DATE`), helpers cliente `JSON_PARSE`/`JSON_STRINGIFY` (Web/Desktop, Android, iOS y `aion_sim`), `#CMP_UiDataTable` con altura acotada, PWA auto-generada (`manifest.webmanifest` + `sw.js`), `lang`/`[i18n]` (`aionT`)/`routing = "hash"|"history"` en `aion.toml` + `document.title` dinámico (`FLEX[title]`), a11y nativa (ARIA/`role`/`alt`/`aria_label`/`for`), `IMG` `LruCache` + disco + `inSampleSize` (Android), `OnBackInvokedDispatcher` (API 33+), `on_401` asíncrono (iOS), Share Sheet (`MediaStore`+`ACTION_SEND` / `UIActivityViewController`), helpers cliente `BASE64_ENCODE(bytes|str) -> str` y `BASE64_DECODE(str) -> bytes` (RFC 4648, por chunks en Web/Desktop, `android.util.Base64` en Android, `Data` en iOS y `aion_sim`, compatibles con `DOWNLOAD` y `PICK_FILE`), `sourceMap` + `aionReportError`, endurecimiento release móvil (`usesCleartextTraffic="false"` / `NSAllowsLocalNetworking`), temas `#THEME`, librerías estándar puras embebidas (`#USE "aion/ui"`, `aion/math`, `aion/validate`, `aion/robotics`), layout `taffy`, Hot Reload en `aion web`, `aion dev android` y `aion dev ios`, `aion preview` y paridad en `aion conformance`. | Mejoras de rendimiento WebGPU/WASM y animaciones declarativas avanzadas. |
| **CLI, LSP y MCP (`aion-cli`)** | Binario global `aion` (`create`, `import`, `migrate`, `parse`, `check --fix`, `fmt`, `test`, `preview`, `patch`, `web`, `run`, `dev android`, `dev ios`, `conformance`, `ext catalog/install/checkout/build/new/unlink`, `lsp`, `build web/android/ios/ipa/windows/desktop/server/esp32/rt/embedded` con `--installer`/`--sign-identity`/`--bundle-id`, `mcp`), extensión VS Code/Antigravity (`editors/vscode-aion`), **21 herramientas MCP** sobre `stdio` y Skill global `aion-language`. | Herramientas avanzadas de migración asistida y filtrado modular en `aion_query`. |

---

## Estructura del Workspace

| Crate / Directorio | Descripción |
| :--- | :--- |
| `crates/aion-ast` | Grafo plano, tipos, especificación centralizada (`spec.rs`), *lowering* de `#CMP`, *unparser* canónico y motor de parches transaccionales. |
| `crates/aion-ir` | Representación intermedia normalizada compartida entre targets UI (`web_build`, `web`, `android`, `ios`, `desktop`, `embedded`, `sim`, `preview`). |
| `crates/aion-parser` | Lexer y parser `chumsky` con recuperación multi-error, resolución recursiva de `#USE` y diagnósticos JSON. |
| `crates/aion-ext` | Cargador/validador ABI v1 (`schema.json`), runtime WebAssembly (`wasmi` con *fuel* y capacidades), registro de plugins (`ExtPlugin`) y generador WIT. |
| `crates/aion-checker` | Verificador estático modular de tipos, enums `#E`, `opt<T>`, ciclos, contratos `#EXT`, `@err`, `@sensitive`, `CANVAS`, `#JOB:RT`, *overflow* con Taffy y `suggested_patch`. |
| `crates/aion-runtime-net` | Servidor HTTP `axum` + `tokio`, pipeline `#MW`, evaluador `#FN`/`#API`/`#JOB`/`#TASK`, Protobuf binario dinámico (`prost-reflect`) + JSON y `/__aion/schema.proto`. |
| `crates/aion-runtime-ui` | Reactividad (`Signals`), layout `taffy` (`mobile` + `desktop`), puente `CALL(#API...)` y renderizador GPU (`wgpu` + `cosmic-text`). |
| `crates/aion-web-wasm` | Runtime cliente compilable a `wasm32-unknown-unknown` (`aion build web --wasm`). |
| `crates/aion-*-stub` | *Stubs* precompilados zero-Rust (`aion-server-stub`, `aion-desktop-stub`, `aion-embedded-stub`) para binarios autónomos `AIONBIN1`. |
| `crates/aion-cli` | Binario `aion`, generadores multiplataforma (Web, Android, iOS, Windows, Desktop, Server AOT, ESP32, RT C99 con Seqlock SHM `aion_rt_shm.h`, Embedded), `aion rt bench`, `aion rt monitor`, `aion migrate`, `aion_sim`, `aion_preview`, `aion_query`, `aion test`, `aion lsp`, `aion conformance` y servidor MCP (21 herramientas). |
| `ext-registry.json` | Catálogo curado de módulos `#EXT` alojados en repositorios independientes de GitHub (soporta `aion ext catalog/install/checkout/build/new/unlink` y `aion_ext`). |
| `stdlib/` | Librerías estándar embebidas 100% en AION puro: `ui.aion` (`#USE "aion/ui"`), `math.aion` (`aion/math`), `validate.aion` (`aion/validate`) y `robotics.aion` (`aion/robotics`). |
| `editors/vscode-aion` | Extensión de sintaxis y cliente LSP (`aion lsp`) para VS Code / Antigravity. |
| `plugins/` y `dist/` | Plugins base (`aion-ext-http`, `fs`, `crypto`, `sqlite`), plugins WebAssembly (`*-wasm`) y paquetes listos para instalar (`dist/aion-ext-*`, incluyendo `can` CiA 402, `ethercat`, `mavlink`, `ros2`, `charts`, `biometrics`, `firebase`, `firestore`, `mongo`, etc.). |
| `benchmarks/` | Suite reproducible de benchmarks AI-First comparando AION vs React+TS vs Flutter ([RESULTS.md](./benchmarks/RESULTS.md)). |
| `manifests/` | Manifiestos JSON ABI v1 de módulos externos (`#EXT`). |
| `.agents/skills/aion-language/` | Skill global (`SKILL.md` + `references/deploy_and_cli.md`) para agentes en Antigravity. |

---

## Guía de Instalación en un Nuevo Dispositivo (macOS / Linux / Windows)

Para que **AION** quede instalado globalmente en tu máquina (como Rust o Go) y cualquier agente de **Antigravity** lo reconozca desde cualquier carpeta, necesitas 3 cosas:
1. El binario `aion` (`aion.exe` en Windows) en tu `PATH`.
2. El **Skill global** `aion-language` en `~/.gemini/config/skills/aion-language/SKILL.md` (`%USERPROFILE%\.gemini\config\skills\aion-language\SKILL.md` en Windows).
3. El **servidor MCP global** en `~/.gemini/config/mcp_config.json` (`%USERPROFILE%\.gemini\config\mcp_config.json` en Windows).

### Requisitos Previos
- **Rust y Cargo:**
  - macOS: `brew install rust` o [rustup.rs](https://rustup.rs)
  - Windows: [rustup-init.exe](https://rustup.rs) (incluye `cargo` y `rustc`; requiere Visual Studio Build Tools C++)
- **Python 3** (solo para `install.sh` en macOS/Linux; `install.ps1` en Windows usa PowerShell nativo y no necesita Python).

### Opción A: Instalación Automática (1 comando)

**macOS / Linux:**
```bash
git clone https://github.com/GrupoEHO/AION.git
cd AION
chmod +x install.sh
./install.sh
```

**Windows (PowerShell):**
```powershell
git clone https://github.com/GrupoEHO/AION.git
cd AION
powershell -ExecutionPolicy Bypass -File .\install.ps1
```

El instalador compila `aion` en modo `release`, lo agrega a tu `PATH` de usuario (`%USERPROFILE%\.aion\bin\aion.exe` en Windows; `/opt/homebrew/bin/aion` o `/usr/local/bin/aion` en macOS/Linux), instala el skill global `aion-language` y registra el servidor MCP `aion` en `mcp_config.json` sin borrar otros servidores existentes.

---

### Opción B: Instalación Manual Paso a Paso

#### 1. Clonar y compilar `aion`
```bash
git clone https://github.com/GrupoEHO/AION.git
cd AION
cargo build --release --bin aion
```

#### 2. Agregar `aion` al `$PATH` global
En **macOS (Apple Silicon / Homebrew)**:
```bash
ln -sf "$(pwd)/target/release/aion" /opt/homebrew/bin/aion
```
En **macOS (Intel) / Linux**:
```bash
ln -sf "$(pwd)/target/release/aion" /usr/local/bin/aion
# O si prefieres sin sudo:
# mkdir -p ~/.local/bin && ln -sf "$(pwd)/target/release/aion" ~/.local/bin/aion
```

Verifica que quedó en el `$PATH`:
```bash
which aion
```

#### 3. Instalar el Skill Global en Antigravity
Esto permite que cualquier agente en cualquier workspace reconozca la sintaxis de AION automáticamente:
```bash
mkdir -p ~/.gemini/config/skills/aion-language
cp .agents/skills/aion-language/SKILL.md ~/.gemini/config/skills/aion-language/SKILL.md
```

#### 4. Configurar el Servidor MCP Global en Antigravity
Edita (o crea) `~/.gemini/config/mcp_config.json` reemplazando `/RUTA/ABSOLUTA/A/AION` por la ruta real donde clonaste el repositorio:

```json
{
  "mcpServers": {
    "aion": {
      "command": "/RUTA/ABSOLUTA/A/AION/target/release/aion",
      "args": [
        "mcp",
        "--manifests-dir",
        "/RUTA/ABSOLUTA/A/AION/manifests"
      ]
    }
  }
}
```

#### 5. Recargar Antigravity y Verificar
1. En Antigravity ve a **Additional Options (`...`) > MCP Servers** y verifica que aparezca **`aion`** con las **21 herramientas**:
   - Núcleo y análisis: `aion_create`, `aion_check`, `aion_autofix`, `aion_patch`, `aion_inspect_ext`, `aion_ext`, `aion_layout_tree`, `aion_spec`, `aion_query`
   - Simulación, pruebas y previsualización: `aion_sim`, `aion_preview`, `aion_test`
   - Compilación multiplataforma: `aion_build_web`, `aion_build_android`, `aion_build_ios`, `aion_build_windows`, `aion_build_desktop`, `aion_build_server`, `aion_build_esp32`, `aion_build_rt`, `aion_build_embedded`
2. Abre una **conversación nueva** en cualquier carpeta vacía y prueba pedirle al agente:
   > *"Crea un proyecto nuevo llamado `mi_app` en AION y valídalo con `aion_check`"*

---

## Comandos del CLI `aion`

```bash
# Crear un proyecto mínimo canónico (aion.toml, app.aion, AGENTS.md)
aion create mi_app

# Validar sintaxis, tipos, #EXT, @err y layout móvil/desktop (salida JSON; --fix aplica suggested_patch)
aion check examples/promg_web_demo.aion --fix

# Ejecutar tests nativos (#TEST_*:UI y #TEST_*:API) de forma determinista y headless
aion test examples/task_tracker_v02.aion

# Previsualizar pantallas (SVG determinista o captura viva en Web/Android/iOS)
aion preview examples/task_tracker_v02.aion --platform web --mode render --viewport mobile

# Ver el AST plano en JSON
aion parse examples/promg_web_demo.aion

# Formatear canónicamente un archivo .aion desde el AST (convierte argumentos UI posicionales legacy a clave:valor)
aion fmt app.aion --write

# Aplicar parches transaccionales (UPSERT/SET_PROP/APPEND_EVENT o ADD/PATCH/DEL), validar y guardar
aion patch app.aion patch.json --write

# Levantar demo web interactiva + backend HTTP/Protobuf en http://127.0.0.1:8080
aion web examples/promg_web_demo.aion

# Compilar un Android App Bundle (.aab) listo para Google Play (lee aion.toml automáticamente)
aion build appbundle --release

# Compilar app nativa iOS (.app para Simulador/Dispositivo) o paquete .ipa (requiere macOS + Xcode)
aion build ios --simulator
aion build ipa --release --no-codesign
# Con firma de Apple Developer para App Store / TestFlight:
# aion build ipa --release --team-id TU_TEAM_ID --bundle-id com.tuempresa.miapp

# Compilar un bundle Web estático de producción en build/web/ (HTML ligero o WebAssembly real con --wasm)
aion build web --release
aion build web --wasm --release

# Compilar controlador Hard Real-Time C99 zero-heap (Linux PREEMPT_RT o Zephyr) o firmware ESP-IDF
aion build rt --target linux-rt examples/scara_teach_pendant.aion
aion build esp32 --chip esp32s3 app.aion

# Levantar solo el servidor HTTP/Protobuf de producción
aion run app.aion

# Ejecutar servidor LSP (VS Code / Antigravity) o servidor MCP por stdio
aion lsp --manifests-dir ./manifests
aion mcp --manifests-dir ./manifests
```

## Benchmark AI-First (AION vs React+TS vs Flutter)

Prueba reproducible de 6 aplicaciones interactivas reales (gastos con `@persist`, Pomodoro con `@tick`/`MODAL`, CRM multipantalla, dashboard autenticado con `@sensitive`, notas SQLite offline y lienzo `CANVAS`) generadas en **un solo intento ciego** (*first-shot*, cero acceso a compiladores/tests previos) por el mismo modelo:

| Stack | First-Shot Pass | Líneas promedio | Tokens de salida promedio | Ahorro de salida en AION | Verificación estática de layout |
| :--- | :---: | :---: | :---: | :---: | :---: |
| **AION** | **6/6 (100%)** | **35** | **544.0** | — | **Sí (`mobile` + `desktop` vía Taffy)** |
| **React + TypeScript** | 6/6 (100%) | 246 | 1,621.5 | **66.5% menos (3.0×)** | No (`jsdom` sin motor de layout) |
| **Flutter / Dart** | 6/6 (100%) | 234 | 1,912.7 | **71.6% menos (3.5×)** | No estática |

- Reporte completo y metodología: [benchmarks/RESULTS.md](./benchmarks/RESULTS.md) y [benchmarks/README.md](./benchmarks/README.md).
- Reproducir en local: `powershell -ExecutionPolicy Bypass -File benchmarks/run_compare.ps1 -AionSubmissionsDir benchmarks/runs/blind-3way-aion -ReactSubmissionsDir benchmarks/runs/blind-3way-react -FlutterSubmissionsDir benchmarks/runs/blind-3way-flutter`.

## Desarrollo y Pruebas
```bash
cargo test --workspace
```

## Módulos Diferidos Autenticados (`#USE_DEFERRED` y Code-Splitting)
Para aplicaciones empresariales multi-módulo (ej. ERPs multi-tenant), AION permite dividir el bundle en un `core` mínimo público y *chunks* por módulo servidos únicamente tras autenticación y validación de licencias (`403 Forbidden` en caso contrario):

```aion
#USE_DEFERRED:invoices "libs/invoices.aion" entry:#N_scr_invoices
#USE_DEFERRED:sales "libs/sales.aion" entry:#N_scr_sales depends:[invoices]

#N_router:ROUTER[initial:#N_scr_home, deferred:true, grow:1]{#N_scr_home}
#N_btn_sales:BTN[w:160, h:40, r:8, bg:#2563EB]{#N_lbl_sales} @tap->{ LOAD_MODULE("sales"); NAV(#N_scr_sales) } @err->TOAST("Módulo no contratado")
#ACT_logout { UNLOAD_MODULES(); #S_token = ""; NAV(#N_scr_home) }
```

- **Configuración en `aion.toml`:** `[deferred_modules]` (`base_url`, políticas `web`/`desktop`/`mobile = "remote" | "embedded"`) y `[deferred_modules.headers]` con interpolación reactiva (`Authorization = "Bearer {#S_token}"`).
- **Salida segura por defecto (`aion build web`):** emite el estático público en `build/web/public/` (`index.html`, `core.bundle.json`, `manifest.json`) y los *chunks* privados en `build/web/modules/` (`manifest.json`, `<modulo>.chunk.json`, con hash SHA-256 y `buildHash`). Los proyectos sin `#USE_DEFERRED` siguen emitiendo un solo `build/web/aion_bundle.json` sin cambios.
- **Multiplataforma:** soporte nativo en Web (JS/WASM), Desktop (`wry`), Android, iOS, `aion web` (`/__aion/modules/{module}`) y `aion_sim` (`module_mocks`).
