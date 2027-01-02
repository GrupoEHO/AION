# Arquitectura Oficial de AION (Modelo de 4 Capas)

AION está diseñado para mantenerse **pequeño, determinista y verificable estáticamente** por compiladores y agentes de IA. Para evitar que el lenguaje crezca como un monolito, toda funcionalidad pertenece estrictamente a una de las siguientes 4 capas y **todo cambio debe respetar obligatoriamente las reglas AI-First definidas en [DESIGN_GUIDELINES.md](./DESIGN_GUIDELINES.md)**.

---

## Capa 1: Lenguaje Base (`aion-core`) — *Congelado y atemporal*

Contiene únicamente la gramática plana, el sistema de tipos, la IR normalizada y las garantías estáticas del compilador (`aion-ast`, `aion-ir`, `aion-parser`, `aion-checker`):

- **Grafo plano sin anidación:** `#CFG`, `#EXT`, `#USE`, `#USE_DEFERRED`, `#SRV`, `#MW`, `#E`, `#M`, `#API`, `#FN`, `#JOB` (`CRON`, `EVERY`, `RT`), `#TASK`, `#THEME`, `#TEST`, `#S`, `#C`, `#ACT`, `#CMP`, `#N` (con IDs semánticos como `#N_inicio`, `#S_total`, `#E_Estado`, `#M_Gasto`, `#API_listar`, `#FN_transformar`, `#JOB_sync`, `#TASK_migrar`, `#TEST_flujo`).
- **Tipos:** `i32`, `f64`, `str`, `bool`, `bytes`, `ts`, `list<T>`, `map<K,V>`, `opt<T>` (desempaquetado seguro con `??`), `#E_<id>` (enums nominales), `#M_<id>` (con restricciones declarativas y valores por defecto), `@ExtType`.
- **Expresiones y control de flujo:** operadores aritméticos, lógicos (`!`, `&&`, `||`) y de comparación, concatenación de texto, `let`/`let mut`, ramas `if`/`else` con `bool` estricto, bucles `for item in list` (`break`/`continue`), guardas condicionales `@evento if <expr> -> <acción>`, acciones parametrizadas `#ACT_<id>(p:T)`, módulos diferidos autenticados (`#USE_DEFERRED`, `LOAD_MODULE`, `UNLOAD_MODULE`, `UNLOAD_MODULES`, `MODULE_LOADED`), `? ERR(...)`, `-> RET / NEXT`.
- **Verificación estática:** tipos estrictos, detección de ciclos (`E_CIRCULAR_REF`, `E_MODULE_CYCLE`), fronteras de visibilidad entre `core` y módulos diferidos (`E_DEFERRED_BOUNDARY_VIOLATION`, `E_UNDECLARED_MODULE_DEP`), `@err` obligatorio en `CALL`, `LOAD_MODULE` y `NAV` diferido, seguridad Hard Real-Time en `#JOB:RT` (`E_RT_HEAP_ALLOC`, `E_RT_BLOCKING_CALL`, `E_RT_UNBOUNDED_LOOP`, `E_RT_MISSING_FAULT_HANDLER`), prevención de desbordamientos con Taffy (`E_UI_OVERFLOW`), pruebas nativas (`aion test`), previsualización determinista (`aion preview`), formateador canónico (`aion fmt`), servidor LSP (`aion lsp`) y parcheo transaccional (`aion patch --write`).

**Regla:** Ninguna dependencia de proveedor, moda visual ni hardware específico entra en `aion-core`.

---

## Capa 2: Framework Visual Base (`aion-ui`) — *16 primitivas ortogonales (conjunto final cerrado)*

Conjunto mínimo y componible medido por Taffy y compilado 1:1 a Web/WASM, Android nativo y SwiftUI:

| Categoría | Primitivas | Propósito |
| :--- | :--- | :--- |
| **Estructura y navegación (6)** | `ROOT`, `FLEX`, `LIST`, `ROUTER`, `MODAL`, `NAV` | Contenedores, listas dinámicas `list<#M>`, multipantalla y diálogos |
| **Entrada / Formularios (4)** | `BTN`, `INP`, `SEL`, `SW` | Botones, texto/números, dropdown nativo, switch booleano |
| **Presentación y gráficos (6)** | `TXT`, `IMG`, `ICON`, `PROG`, `RING`, `CANVAS` | Texto reactivo, imágenes, iconos vectoriales, progreso lineal/circular y lienzo vectorial/por píxel (`CustomPaint`) |

Widgets compuestos (tarjetas, calendarios, gráficas, firmas, selectores complejos, temas) deben construirse componiendo estas 16 primitivas (incluyendo `CANVAS`) en librerías externas importables mediante `#USE "ruta/lib.aion"`, sin añadir sintaxis especial al compilador.

> **Regla de congelamiento visual:** Las 16 primitivas de `aion-ui` son el conjunto base cerrado definitivo del lenguaje. **Todo widget que no esté entre estas 16 primitivas directas DEBE implementarse como librería externa**, ya sea:
> 1. **Librería externa de UI compuesta (100% AION)** importada con `#USE "ruta/componente.aion"`, o
> 2. **Librería externa nativa (`#EXT`)** declarando widgets en su manifiesto ABI (`widgets`) e invocada como `#N_id:alias.WidgetName[w, h, ...]{}` (verificada estáticamente por `aion_check` y medida por Taffy).
>
> Para **iconos**, `ICON[size:24, color:#0F172A]{"nombre"}` incluye un catálogo base curado en `aion/std` (~65 iconos generales vectoriales 24×24, estilo Flutter `Icons.*`), y además permite importar o exportar packs externos/propios mediante `#EXT:pack = "org/icons@1.0"` (campo `icons` en el manifiesto ABI) usando `"pack:nombre"`.
>
> Para **gráficos personalizados y dibujo píxel por píxel**, `CANVAS[w:350, h:360, bg:#0F172A, bind:#S_cmds]` renderiza comandos declarativos (`rect`, `circle`, `arc`, `line`, `path`, `text`, `pixel`, `pixels`) sobre `<canvas>` 2D HiDPI (Web/WASM), `android.graphics.Canvas` (Android) y SwiftUI `Canvas` / Metal (iOS), con eventos `@tap` y `@drag` exponiendo coordenadas locales `item.x` y `item.y`.

---

## Capa 3: Librería Estándar Incluida (`aion/std`) — *Zero-config*

Utilidades transversales incluidas en el binario `aion` con comportamiento uniforme en todas las plataformas:

- **Colecciones:** `PUSH(#S, val)`, `SETAT(#S, idx, val)`, `REMOVE(#S, idx)`, `UPDATE_WHERE(#S, "campo", match, { ... })`, `REMOVE_WHERE(#S, "campo", match)`, `SUM(#S, "campo"?)`, `SUM_WHERE(#S, "sum", "where", val)`, `COUNT(#S)`, `COUNT_WHERE(#S, "where", val)`, `FILTER(#S, "where", val)`, `FILTER_CONTAINS(#S, "campo", q)`, `SORT_BY(#S, "campo", "asc"|"desc")`, `LEN(v)`, `LIST_PUSH(list, item)`, `CONTAINS(hay, needle)`, `MAP_GET(map, key, default?)`.
- **Texto, codificación, regex y JSON:** `TRIM(s)`, `LOWER(s)`, `UPPER(s)`, `REPLACE(s, from, to)`, `SPLIT(s, sep)`, `JOIN(list, sep)`, `URL_ENCODE(s)`, `URL_DECODE(s)`, `BASE64_ENCODE(data: bytes|str) -> str` (RFC 4648 con padding `=`, disponible en backend, `aion_sim`, Web/Desktop por chunks, Android `android.util.Base64` e iOS `Data`), `BASE64_DECODE(b64: str) -> bytes` (tolera espacios/saltos de línea y ausencia de padding; devuelve `bytes` vacío en entrada inválida), `CSV_PARSE(raw)`, `CSV_STRINGIFY(rows)`, `REGEX_MATCH(s, pat)`, `REGEX_REPLACE(s, pat, repl)`, `REGEX_FIND(s, pat)`, `JSON_PARSE(raw, #M_Model?)` (seguro en cliente: devuelve `{}` en vacío/inválido), `JSON_STRINGIFY(val)` (UTF-8 en servidor y cliente; `"null"` para `null`).
- **Archivos y media en cliente:** `PICK_FILE(accept?) -> map<str,any>`, `PICK_FILES(accept?) -> list<map<str,any>>`, `CANVAS_TO_PNG(#N_canvas) -> bytes`, `DOWNLOAD(data, filename?, mime?)` (compatible directamente con `BASE64_DECODE(...)`).
- **Formato, conversión y cálculo:** `FMT_TIME(segundos)`, `FMT_MONEY(monto, simbolo?)`, `FMT_DATE(iso_o_ts, fmt?)`, `PARSE_DATE(valor, fmt?)`, `DATE_PARSE`, `DATE_ADD`, `DATE_DIFF`, `DATE_PARTS`, `CLIPBOARD(texto)`, `ROUND(num, decimales?)`, `MIN`, `MAX`, `CLAMP`, `ABS`, `FLOOR`, `CEIL`, `SQRT`, `POW`, `HYPOT`, `SIN`, `COS`, `TAN`, `ASIN`, `ACOS`, `ATAN`, `ATAN2`, `LN`, `LOG10`, `EXP`, `LERP`, `SIGN`, `RAD`, `DEG`, `PI`, `AVG`, `RAND`, `RAND_INT`, `TO_INT`, `TO_FLOAT`, `TO_STR`.
- **Identidad, tiempo y consola:** `UID()`, `NOW()`, `SLEEP(ms)` (cooperativo con `ctx.is_cancelled()`), `LOG(msg, level?)` (imprime en `stderr` sin ensuciar el JSON de `stdout`), `@init`, `@tick` / `@tick<ms>`.
- **Estado y feedback:** persistencia local opt-in de `#S` con `@persist` (`localStorage` / `SharedPreferences` / `UserDefaults`), protección en memoria con `@sensitive`, temas declarativos `#THEME` y `TOAST(msg)`.
- **Librerías estándar embebidas en AION puro (`stdlib/`):**
  - `#USE "aion/ui"`: kit de componentes frontend opt-in embebido en el binario `aion` (sin descargas; los proyectos backend/CLI no lo cargan), implementado 100% en AION puro (`#CMP_*` con parámetros por defecto y `#SLOT`) sobre las 16 primitivas congeladas de `aion-ui` (`UiBtn`, `UiBtnTonal`, `UiBtnOutlined`, `UiBtnGhost`, `UiBtnDanger`, `UiBtnGradient`, `UiIconBtn`, `UiFab`, `UiTextField`, `UiOutlinedField`, `UiDateField`, `UiSliderField`, `UiDropdown`, `UiSearchSelect`, `UiSwitchTile`, `UiChip`, `UiIconChip`, `UiBadge`, `UiAlert`, `UiAvatar`, `UiAppBar`, `UiBottomNav`, `UiPage`, `UiResponsiveRow`, `UiKpiGrid`, `UiCardGrid`, `UiCard`, `UiStatCard`, `UiListTile`, `UiAccordion`, `UiEmptyState`, `UiDialog`, `UiBottomSheet`, `UiDrawer`, `UiDivider`, `UiSpacer`, y los componentes de escritorio `UiSidebar`, `UiToolbar`, `UiTabs`, `UiDataTable`). Funciona 1:1 en Web/WASM, Desktop (Windows/macOS/Linux), Android nativo y SwiftUI (iOS) con verificación estática de Taffy, `aion_preview` y `aion_sim`.
  - `#USE "aion/math"`: vectores 2D/3D (`#M_Vec2`, `#M_Vec3`) y utilidades matemáticas (`#FN_remap`, `#FN_smoothstep`, `#FN_vec2*`, `#FN_vec3*`).
  - `#USE "aion/validate"`: validadores puros (`#FN_is_email`, `#FN_is_url`, `#FN_is_uuid`, `#FN_is_phone`, `#FN_is_not_empty`, `#FN_is_positive`, `#FN_in_range`).
  - `#USE "aion/robotics"`: librería zero-heap y `rt_safe` para `#JOB:RT` (PID, filtros complementarios, trayectorias cúbicas/quínticas, cuaterniones, cinemática FK/IK de SCARA 4-DOF y PUMA 3-DOF, mezclador cuadricóptero X y geofencing).

---

## Capa 4: Ecosistema Externo (`#EXT` con ABI JSON + WASM/WIT) — *Opt-in e intercambiable*

Todo lo que depende de SDKs externos, credenciales, infraestructura o permisos sensibles del sistema operativo se integra mediante `#EXT:alias = "org/pkg@ver"` validado contra un manifiesto ABI:

- **SDK base incluido en `aion` (4 primitivas locales de SO/red/almacenamiento):** `aion/http` (protección SSRF), `aion/fs` (jail por defecto en servidor vía `AION_FS_ROOT`/cwd), `aion/crypto` (paridad completa runtime + AOT), `aion/sqlite` (SQLite embebido en archivo local `.db` con modo WAL y paginación `query_page` en backend/desktop, `android.database.sqlite.SQLiteDatabase` nativo en Android, `SQLite3` nativo en iOS y SQLite in-memory en `aion_sim`; puede sobrescribirse por proyecto con `aion-ext-sqlite` WASM para Turso/libSQL). Además, `aion/offline@1.0` (manifiesto local en `manifests/aion-offline-1.0.0.json`, runtime cliente integrado en Web `localStorage`+`IndexedDB`, Desktop archivo JSON atómico vía IPC, Android `SharedPreferences`+`ConnectivityManager`, iOS `UserDefaults`+`URLSession`, y `SimOfflineState` en `aion_sim`) ofrece caché multi-empresa aislado por `cid`, detección de conectividad y cola persistente FIFO de mutaciones (`queue_push`/`queue_list`/`queue_drain`).
- **Plugins dinámicos externos WebAssembly (`.wasm`) y nativos de plataforma (`web`/`android`/`ios`/`c`) vía GitHub + Modo Editable:** Todo lo demás (`aion/dotenv`, `aion/mongo`, `aion/postgres`, `aion/redis`, `aion/s3`, `aion/firebase-auth`, `aion/firebase-analytics`, `aion/camera`, `aion/barcode`, `aion/device`, `aion/ble`, `aion/updater`, `aion/can`, etc.) vive en repositorios independientes de GitHub referenciados en el catálogo `ext-registry.json` (`manifest.json` + `plugin.wasm` ABI v1 o fuentes nativas de plataforma). Se instala por ID corto (`aion ext install aion/sat`) o URL de GitHub (`aion ext install github.com/owner/repo@v1.0.0`, con hash SHA-256 en `aion.lock`) y se edita en caliente desde cualquier proyecto con `aion ext checkout` → editar → `aion ext build` → `aion ext unlink` (y vía MCP `aion_ext`).
- **Dispositivo, Hardware, Robótica y Escritorio Nativo:** `aion/desktop@1.0` (diálogos nativos `open_file`/`open_files`/`save_file`/`pick_dir`/`confirm`/`alert` vía `rfd`, control de ventana `set_title`/`set_size`/`minimize`/`maximize`/`set_fullscreen`/`set_always_on_top`/`window_info`/`open_window`/`quit` vía `tao` IPC concurrente, llavero nativo `secret_set`/`secret_get`/`secret_del`, impresión `list_printers`/`print_pdf`, *drag & drop* `aion:file-drop` y `open_external`, verificable estáticamente y simulable con `desktop_mocks` en `aion_sim`), `aion/updater@1.0`, drivers de robótica y buses industriales en C con capacidad `hw` y marca `rt_safe` (`aion/can`, `aion/mavlink`, `aion/ros2`, `aion/esp32-*`), `aion/biometrics@1.0`, `aion/charts@1.0`, `aion/device@1.0` (GPS, almacenamiento cifrado, Share Sheet, háptico) y `aion/ble@1.0`. *(Nota: `BEEP()` y `NOTIFY()` están disponibles hoy en el runtime para prototipado rápido y migrarán progresivamente a `aion/device` con permisos declarativos).*
- **Paquetes visuales de comunidad:** librerías de componentes compuestos (gráficas, mapas, tablas) encima de las 16 primitivas de `aion-ui`.
