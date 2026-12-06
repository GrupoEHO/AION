<<<<<<< HEAD
# Arquitectura Oficial de AION (Modelo de 4 Capas)

AION está diseñado para mantenerse **pequeño, determinista y verificable estáticamente** por compiladores y agentes de IA. Para evitar que el lenguaje crezca como un monolito, toda funcionalidad pertenece estrictamente a una de las siguientes 4 capas y **todo cambio debe respetar obligatoriamente las reglas AI-First definidas en [DESIGN_GUIDELINES.md](./DESIGN_GUIDELINES.md)**.

---

## Capa 1: Lenguaje Base (`aion-core`) — *Congelado y atemporal*

Contiene únicamente la gramática plana, el sistema de tipos y las garantías estáticas del compilador (`aion-ast`, `aion-parser`, `aion-checker`):

- **Grafo plano sin anidación:** `#CFG`, `#EXT`, `#USE`, `#SRV`, `#MW`, `#M`, `#API`, `#FN`, `#JOB`, `#TASK`, `#S`, `#C`, `#ACT`, `#CMP`, `#N` (con IDs semánticos como `#N_inicio`, `#S_total`, `#M_Gasto`, `#API_listar`, `#FN_transformar`, `#JOB_sync`, `#TASK_migrar`).
- **Tipos:** `i32`, `f64`, `str`, `bool`, `bytes`, `ts`, `list<T>`, `map<K,V>`, `#M<id>`, `@ExtType`.
- **Expresiones y control de flujo:** operadores aritméticos, lógicos (`!`, `&&`, `||`) y de comparación, concatenación de texto, `let`/`let mut`, ramas `if`/`else` con `bool` estricto, bucles `for item in list` (`break`/`continue`), guardas condicionales `@evento if <expr> -> <acción>`, `? ERR(...)`, `-> RET / NEXT`.
- **Verificación estática:** tipos estrictos, detección de ciclos (`E_CIRCULAR_REF`), `@err` obligatorio en `CALL`, prevención de desbordamientos con Taffy (`E_UI_OVERFLOW`), formateador canónico (`aion fmt`) y parcheo transaccional (`aion patch --write`).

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
- **Texto, regex y JSON:** `TRIM(s)`, `LOWER(s)`, `UPPER(s)`, `REPLACE(s, from, to)`, `SPLIT(s, sep)`, `JOIN(list, sep)`, `REGEX_MATCH(s, pat)`, `REGEX_REPLACE(s, pat, repl)`, `REGEX_FIND(s, pat)`, `JSON_PARSE(raw)`, `JSON_STRINGIFY(val)`.
- **Formato, conversión y cálculo:** `FMT_TIME(segundos)`, `FMT_MONEY(monto, simbolo?)`, `FMT_DATE(iso_o_ts, fmt?)`, `CLIPBOARD(texto)`, `ROUND(num, decimales?)`, `MIN(a, b)`, `MAX(a, b)`, `CLAMP(v, lo, hi)`, `ABS(n)`, `FLOOR(n)`, `CEIL(n)`, `TO_INT(v)`, `TO_FLOAT(v)`, `TO_STR(v)`.
- **Identidad, tiempo y consola:** `UID()`, `NOW()`, `SLEEP(ms)` (cooperativo con `ctx.is_cancelled()`), `LOG(msg, level?)` (imprime en `stderr` sin ensuciar el JSON de `stdout`), `@init`, `@tick` / `@tick<ms>`.
- **Estado y feedback:** persistencia local opt-in de `#S` con `@persist` (`localStorage` / `SharedPreferences` / `UserDefaults`), protección en memoria con `@sensitive` y `TOAST(msg)`.
- **Librería estándar de componentes UI (`#USE "aion/ui"`):** kit de componentes frontend opt-in embebido en el binario `aion` (sin descargas; los proyectos backend/CLI no lo cargan), implementado 100% en AION puro (`#CMP_*` con parámetros por defecto y `#SLOT`) sobre las 16 primitivas congeladas de `aion-ui` (`UiBtn`, `UiBtnTonal`, `UiBtnOutlined`, `UiIconBtn`, `UiFab`, `UiTextField`, `UiDropdown`, `UiSearchSelect`, `UiSwitchTile`, `UiChip`, `UiIconChip`, `UiBadge`, `UiAppBar`, `UiPage`, `UiResponsiveRow`, `UiCard`, `UiStatCard`, `UiListTile`, `UiDialog`, `UiSpacer`). Funciona 1:1 en Web/WASM, Android nativo y SwiftUI (iOS) con verificación estática de Taffy y `aion_sim`.

---

## Capa 4: Ecosistema Externo (`#EXT` con ABI JSON + WASM/WIT) — *Opt-in e intercambiable*

Todo lo que depende de SDKs externos, credenciales, infraestructura o permisos sensibles del sistema operativo se integra mediante `#EXT:alias = "org/pkg@ver"` validado contra un manifiesto ABI:

- **SDK base incluido en `aion` (4 primitivas locales de SO/red/almacenamiento):** `aion/http`, `aion/fs`, `aion/crypto`, `aion/sqlite` (SQLite embebido en archivo local `.db` en backend, `android.database.sqlite.SQLiteDatabase` nativo en Android, `SQLite3` nativo en iOS y SQLite in-memory en `aion_sim`; puede sobrescribirse por proyecto con `aion-ext-sqlite` WASM para Turso/libSQL).
- **Plugins dinámicos externos WebAssembly (`.wasm`) y nativos de plataforma (`android`) vía GitHub:** Todo lo demás (`aion/dotenv`, `aion/mongo`, `aion/firebase-auth`, `aion/camera`, `aion/barcode`, etc.) vive fuera del binario `aion` como `manifest.json` + `plugin.wasm` (AION WASM ABI v1 con sandbox de capacidades `env`, `fs_read`, `fs_write`, `clock`, `net`/`http_request` y límite de *fuel*) o como `manifest.json` + sección `android` (`permissions`, `features`, `dependencies`, `sources`, `widget_classes` contra `dev.aion.ext.AionExtHost`). Se instala estilo Go con `aion ext install github.com/owner/repo@v1.0.0` (registrado en `aion.toml`) y se restaura con `aion ext sync` en `./.aion/ext/` o `~/.aion/ext/` sin recompilar `aion` ni requerir un servidor central de paquetes.
- **Dispositivo / Hardware:** `aion/device` (notificaciones programadas en background, audio avanzado, cámara, GPS, biometría, archivos). *(Nota: `BEEP()` y `NOTIFY()` están disponibles hoy en el runtime para prototipado rápido y migrarán progresivamente a `aion/device` con permisos declarativos).*
- **Paquetes visuales de comunidad:** librerías de componentes compuestos (gráficas, mapas, tablas) encima de las 16 primitivas de `aion-ui`.
=======
# Arquitectura Oficial de AION (Modelo de 4 Capas)

AION está diseñado para mantenerse **pequeño, determinista y verificable estáticamente** por compiladores y agentes de IA. Para evitar que el lenguaje crezca como un monolito, toda funcionalidad pertenece estrictamente a una de las siguientes 4 capas y **todo cambio debe respetar obligatoriamente las reglas AI-First definidas en [DESIGN_GUIDELINES.md](./DESIGN_GUIDELINES.md)**.

---

## Capa 1: Lenguaje Base (`aion-core`) — *Congelado y atemporal*

Contiene únicamente la gramática plana, el sistema de tipos y las garantías estáticas del compilador (`aion-ast`, `aion-parser`, `aion-checker`):

- **Grafo plano sin anidación:** `#CFG`, `#EXT`, `#USE`, `#SRV`, `#MW`, `#M`, `#API`, `#FN`, `#JOB`, `#TASK`, `#S`, `#C`, `#ACT`, `#CMP`, `#N` (con IDs semánticos como `#N_inicio`, `#S_total`, `#M_Gasto`, `#API_listar`, `#FN_transformar`, `#JOB_sync`, `#TASK_migrar`).
- **Tipos:** `i32`, `f64`, `str`, `bool`, `bytes`, `ts`, `list<T>`, `map<K,V>`, `#M<id>`, `@ExtType`.
- **Expresiones y control de flujo:** operadores aritméticos, lógicos (`!`, `&&`, `||`) y de comparación, concatenación de texto, `let`/`let mut`, ramas `if`/`else` con `bool` estricto, bucles `for item in list` (`break`/`continue`), guardas condicionales `@evento if <expr> -> <acción>`, `? ERR(...)`, `-> RET / NEXT`.
- **Verificación estática:** tipos estrictos, detección de ciclos (`E_CIRCULAR_REF`), `@err` obligatorio en `CALL`, prevención de desbordamientos con Taffy (`E_UI_OVERFLOW`), formateador canónico (`aion fmt`) y parcheo transaccional (`aion patch --write`).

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
- **Texto, regex y JSON:** `TRIM(s)`, `LOWER(s)`, `UPPER(s)`, `REPLACE(s, from, to)`, `SPLIT(s, sep)`, `JOIN(list, sep)`, `REGEX_MATCH(s, pat)`, `REGEX_REPLACE(s, pat, repl)`, `REGEX_FIND(s, pat)`, `JSON_PARSE(raw)`, `JSON_STRINGIFY(val)`.
- **Formato, conversión y cálculo:** `FMT_TIME(segundos)`, `FMT_MONEY(monto, simbolo?)`, `FMT_DATE(iso_o_ts, fmt?)`, `CLIPBOARD(texto)`, `ROUND(num, decimales?)`, `MIN(a, b)`, `MAX(a, b)`, `CLAMP(v, lo, hi)`, `ABS(n)`, `FLOOR(n)`, `CEIL(n)`, `TO_INT(v)`, `TO_FLOAT(v)`, `TO_STR(v)`.
- **Identidad, tiempo y consola:** `UID()`, `NOW()`, `SLEEP(ms)` (cooperativo con `ctx.is_cancelled()`), `LOG(msg, level?)` (imprime en `stderr` sin ensuciar el JSON de `stdout`), `@init`, `@tick` / `@tick<ms>`.
- **Estado y feedback:** persistencia local opt-in de `#S` con `@persist` (`localStorage` / `SharedPreferences` / `UserDefaults`), protección en memoria con `@sensitive` y `TOAST(msg)`.
- **Librería estándar de componentes UI (`#USE "aion/ui"`):** kit de componentes frontend opt-in embebido en el binario `aion` (sin descargas; los proyectos backend/CLI no lo cargan), implementado 100% en AION puro (`#CMP_*` con parámetros por defecto y `#SLOT`) sobre las 16 primitivas congeladas de `aion-ui` (`UiBtn`, `UiBtnTonal`, `UiBtnOutlined`, `UiIconBtn`, `UiFab`, `UiTextField`, `UiDropdown`, `UiSwitchTile`, `UiChip`, `UiIconChip`, `UiBadge`, `UiAppBar`, `UiPage`, `UiResponsiveRow`, `UiCard`, `UiStatCard`, `UiListTile`, `UiDialog`, `UiSpacer`). Funciona 1:1 en Web/WASM, Android nativo y SwiftUI (iOS) con verificación estática de Taffy y `aion_sim`.

---

## Capa 4: Ecosistema Externo (`#EXT` con ABI JSON + WASM/WIT) — *Opt-in e intercambiable*

Todo lo que depende de SDKs externos, credenciales, infraestructura o permisos sensibles del sistema operativo se integra mediante `#EXT:alias = "org/pkg@ver"` validado contra un manifiesto ABI:

- **SDK base incluido en `aion` (4 primitivas locales de SO/red/almacenamiento):** `aion/http`, `aion/fs`, `aion/crypto`, `aion/sqlite` (SQLite embebido en archivo local `.db` en backend, `android.database.sqlite.SQLiteDatabase` nativo en Android, `SQLite3` nativo en iOS y SQLite in-memory en `aion_sim`; puede sobrescribirse por proyecto con `aion-ext-sqlite` WASM para Turso/libSQL).
- **Plugins dinámicos externos WebAssembly (`.wasm`) y nativos de plataforma (`android`) vía GitHub:** Todo lo demás (`aion/dotenv`, `aion/mongo`, `aion/firebase-auth`, `aion/camera`, `aion/barcode`, etc.) vive fuera del binario `aion` como `manifest.json` + `plugin.wasm` (AION WASM ABI v1 con sandbox de capacidades `env`, `fs_read`, `fs_write`, `clock`, `net`/`http_request` y límite de *fuel*) o como `manifest.json` + sección `android` (`permissions`, `features`, `dependencies`, `sources`, `widget_classes` contra `dev.aion.ext.AionExtHost`). Se instala estilo Go con `aion ext install github.com/owner/repo@v1.0.0` (registrado en `aion.toml`) y se restaura con `aion ext sync` en `./.aion/ext/` o `~/.aion/ext/` sin recompilar `aion` ni requerir un servidor central de paquetes.
- **Dispositivo / Hardware:** `aion/device` (notificaciones programadas en background, audio avanzado, cámara, GPS, biometría, archivos). *(Nota: `BEEP()` y `NOTIFY()` están disponibles hoy en el runtime para prototipado rápido y migrarán progresivamente a `aion/device` con permisos declarativos).*
- **Paquetes visuales de comunidad:** librerías de componentes compuestos (gráficas, mapas, tablas) encima de las 16 primitivas de `aion-ui`.
>>>>>>> 5f1bc0f21ce799cb0f8afc52593a55ca128324b2
