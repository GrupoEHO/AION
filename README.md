> **Idioma:** [English](./README.en.md) | **Español**

<p align="center"><img src="./assets/aion-logo.jpg" alt="AION" width="200"></p>

# AION (AI-Oriented Native Full-Stack Language)

## ¿Qué es AION?

**AION** es un lenguaje de programación full-stack nativo —con compilador, verificador estático, runtimes de backend/UI y servidor MCP escritos en **Rust**— diseñado **exclusivamente para ser escrito, parcheado y mantenido por agentes de IA (LLMs)**.

En AION, un solo archivo `.aion` describe el backend (servidor HTTP/Protobuf, middlewares, funciones, tareas programadas, modelos de datos, endpoints e integraciones externas) y el frontend reactivo (estado `#S`, señales computadas `#C`, acciones `#ACT`, componentes planos `#CMP` y las 16 primitivas congeladas de `aion-ui` en sintaxis canónica `clave:valor`) usando un **grafo plano de nodos** (`#CFG`, `#EXT`, `#USE`, `#SRV`, `#MW`, `#M`, `#API`, `#FN`, `#JOB`, `#TASK`, `#S`, `#C`, `#ACT`, `#CMP`, `#N`).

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
| **Lenguaje, Parser y AST** | Completo: grafo plano (`#CFG`, `#EXT`, `#USE`, `#SRV:HTTP/REMOTE`, `#MW`, `#M`, `#API`, `#FN`, `#JOB`, `#TASK`, `#S`, `#C`, `#ACT`, `#CMP`, `#N`), sintaxis canónica `clave:valor`, *unparser* (`aion fmt --write`), parches transaccionales (`UPSERT`/`SET_PROP`/`APPEND_EVENT`/`DEL`), helpers declarativos (`UPDATE_WHERE`/`REMOVE_WHERE`/`FILTER`/`SORT_BY`), `SWIPE` en `LIST` y modularidad multi-archivo 1:1. | Macros de migración y mejoras ergonómicas de refactorización multi-archivo. |
| **Verificador (`aion-checker`)** | Tipos estrictos (`bool` sin coerción), ciclos (`E_CIRCULAR_REF`), contratos `#EXT`, `@err` obligatorio, `@sensitive`/`@persist`, validación de `CANVAS`, seguridad estática (`E_DYNAMIC_SQL`, `W_CFG_EXPOSURE`), controles `#SRV` (`cors`, `rate_limit`, `max_body`, `timeout_ms`), *overflow* de layout (`E_UI_OVERFLOW`) y `suggested_patch` con `aion check --fix`. | Lint de prefijo modular y análisis estático adicional para targets embebidos. |
| **Backend (`aion-runtime-net` + AOT)** | Servidor HTTP `axum` + `tokio`, middlewares `#MW`, funciones `#FN`, control de flujo (`if`/`else`, `for`, `let mut`), jobs `#JOB` (`CRON`/`EVERY`), tareas `#TASK` CLI, Protobuf binario dinámico (`prost-reflect`), fallback JSON, `/__aion/schema.proto`, compilador AOT `aion build server` (Rust/Axum) y empaquetado *standalone* `AIONBIN1`. | Observabilidad/métricas nativas (OpenTelemetry) y streaming SSE avanzado. |
| **Plugins `#EXT`** | ABI v1 + 4 primitivas locales (`http` con protección SSRF, `fs`, `crypto`, `sqlite` nativo en backend/Android/iOS) + plugins WebAssembly (`.wasm` con *fuel*, capacidades y *pooling* de instancias), `aion.lock` con pinning SHA-256, `aion/desktop`, `aion/biometrics`, `aion/esp32-*` y carga vía `aion ext install/sync` (GitHub sin servidor central). | Registro descentralizado de recetas verificadas y más plugins nativos de hardware. |
| **UI (`aion-runtime-ui` + `aion/ui`)** | 16 primitivas congeladas, motor reactivo `Signals` (`#S`/`#C`/`#ACT`), librería estándar fluida embebida `#USE "aion/ui"` (`#CMP_*` + `#SLOT`, incluyendo `UiSearchSelect`, `UiResponsiveRow`, `UiSidebar`, `UiDataTable`), layout `taffy`, preview web con Hot Reload (`aion web`), `aion dev android` y paridad en `aion conformance` (Sim/Web/Android/iOS). | Mejoras de rendimiento WebGPU/WASM y animaciones declarativas avanzadas. |
| **CLI y MCP (`aion-cli`)** | Binario global `aion` (`create`, `parse`, `check --fix`, `fmt`, `patch`, `web`, `run`, `dev android`, `conformance`, `ext`, `build web/android/ios/ipa/windows/desktop/server/esp32/embedded`, `mcp`), **16 herramientas MCP** sobre `stdio` (incluyendo `aion_query`, `aion_sim` y `aion_build_*`) y Skill global `aion-language`. | Herramientas avanzadas de migración asistida y filtrado modular en `aion_query`. |

---

## Estructura del Workspace

| Crate / Directorio | Descripción |
| :--- | :--- |
| `crates/aion-ast` | Grafo plano, tipos, especificación centralizada (`spec.rs`), *lowering* de `#CMP`, *unparser* canónico y motor de parches transaccionales. |
| `crates/aion-parser` | Lexer y parser `chumsky` con recuperación multi-error, resolución recursiva de `#USE` y diagnósticos JSON. |
| `crates/aion-ext` | Cargador/validador ABI v1 (`schema.json`), runtime WebAssembly (`wasmi` con *fuel* y capacidades), registro de plugins (`ExtPlugin`) y generador WIT. |
| `crates/aion-checker` | Verificador estático de tipos, ciclos, contratos `#EXT`, `@err`, `@sensitive`, `CANVAS`, *overflow* con Taffy y `suggested_patch`. |
| `crates/aion-runtime-net` | Servidor HTTP `axum` + `tokio`, pipeline `#MW`, evaluador `#FN`/`#API`/`#JOB`/`#TASK`, Protobuf binario dinámico (`prost-reflect`) + JSON y `/__aion/schema.proto`. |
| `crates/aion-runtime-ui` | Reactividad (`Signals`), layout `taffy` (`mobile` + `desktop`), puente `CALL(#API...)` y renderizador GPU (`wgpu` + `cosmic-text`). |
| `crates/aion-web-wasm` | Runtime cliente compilable a `wasm32-unknown-unknown` (`aion build web --wasm`). |
| `crates/aion-*-stub` | *Stubs* precompilados zero-Rust (`aion-server-stub`, `aion-desktop-stub`, `aion-embedded-stub`) para binarios autónomos `AIONBIN1`. |
| `crates/aion-cli` | Binario `aion`, generadores multiplataforma (Web, Android, iOS, Windows, Desktop, Server AOT, ESP32, Embedded), simulador `aion_sim`, `aion_query`, `aion conformance` y servidor MCP (16 herramientas). |
| `stdlib/ui.aion` | Librería estándar de componentes UI (`#USE "aion/ui"`) construida 100% en AION puro sobre las 16 primitivas congeladas. |
| `plugins/` | Plugins nativos y WebAssembly (`aion-ext-http`, `fs`, `crypto`, `sqlite`, `mongo`, `firebase`, `dotenv`, etc.). |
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
1. En Antigravity ve a **Additional Options (`...`) > MCP Servers** y verifica que aparezca **`aion`** con las **12 herramientas**:
   - `aion_create`, `aion_check`, `aion_patch`, `aion_inspect_ext`, `aion_layout_tree`, `aion_spec`
   - `aion_query`, `aion_sim`
   - `aion_build_web`, `aion_build_android`, `aion_build_ios`, `aion_build_windows`
2. Abre una **conversación nueva** en cualquier carpeta vacía y prueba pedirle al agente:
   > *"Crea un proyecto nuevo llamado `mi_app` en AION y valídalo con `aion_check`"*

---

## Comandos del CLI `aion`

```bash
# Crear un proyecto mínimo canónico (aion.toml, app.aion, AGENTS.md)
aion create mi_app

# Validar sintaxis, tipos, #EXT, @err y layout móvil/desktop (salida JSON)
aion check examples/promg_web_demo.aion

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

# Levantar solo el servidor HTTP/Protobuf de producción
aion run app.aion

# Ejecutar servidor MCP por stdio (usado por Antigravity / agentes)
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
