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
  - Plugins nativos y de dispositivo: `aion/desktop@1.0.0`, `aion/biometrics@1.0.0` (con soporte `Info.plist` en iOS y servicios híbridos cliente), `aion/camera`, `aion/barcode`, `aion/fcm`, `aion/firestore`, `aion/firebase-storage`, `aion/ws`, `aion/pdf`, `aion/sat`.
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
