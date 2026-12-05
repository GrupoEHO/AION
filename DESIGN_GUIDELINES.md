# AION — Guías de Diseño AI-First (`DESIGN_GUIDELINES.md`)

> **NORMA OBLIGATORIA DE GOBERNANZA**
>
> **AION es un lenguaje diseñado exclusivamente para ser escrito, parcheado, verificado y mantenido por agentes de IA (LLMs).**
>
> **Regla absoluta:** Todo cambio futuro al lenguaje, gramática, AST, verificador (`aion-checker`), runtimes (`aion-runtime-net`, `aion-runtime-ui`, `aion-web-wasm`), generadores de plataforma (`web`, `android`, `ios`), CLI, servidor MCP (`aion-cli`), plugins `#EXT` o documentación **DEBE respetar obligatoriamente estas guías antes de ser aceptado o fusionado**.
>
> Si una propuesta simplifica la escritura manual para humanos a costa de introducir ambigüedad, estado implícito, duplicación o pérdida de verificabilidad para un agente de IA, **la propuesta debe rechazarse o rediseñarse conforme a este documento**.

---

## Principio Rector

**Optimizar para precisión de primer intento (*first-shot accuracy*), parcheo atómico y verificación en ciclo cerrado — NO para brevedad críptica ni atajos humanos.**

Un lenguaje que ahorra 3 tokens por línea pero obliga al agente a adivinar posiciones de parámetros o duplicar lógica termina consumiendo 5× más tokens en reintentos y correcciones.

---

## Las 8 Reglas Obligatorias de Diseño

### 1. Semántica Explícita sobre Posiciones Crípticas (`clave:valor` canónico)
- **Requerido:** Las propiedades de nodos UI y configuración deben preferir claves cortas, fijas y sin ambigüedad (`w`, `h`, `r`, `bg`, `pad`, `pad_x`, `pad_y`, `gap`, `dir`, `justify`, `align`, `scroll`, `grow`, `max_w`, `color`, `size`, `weight`, `bind`, `open`, `initial`, `track`, `fill`, `off`, `on`, `fit`) y valores explícitos (`dir:col|row`, `justify:start|center|end|space_between|space_around`, `align:start|center|end|stretch`).
- **Compatibilidad:** El parser acepta argumentos posicionales legacy por retrocompatibilidad, pero `aion check` emite la advertencia de deprecación `W_POSITIONAL_UI_ARGS` (con `suggested_patch` `UPSERT` determinista) y el formateador canónico (`aion fmt --write` / `aion_patch`) los convierte automáticamente a `clave:valor`.
- **Prohibido:** Introducir nuevas primitivas o propiedades con abreviaturas ambiguas (como `s` para `start` vs `st` para `stretch`) o listas largas de números/hexadecimales sin nombre.
- **Ejemplo canónico objetivo:**
  ```aion
  #N_card:FLEX[dir:col, gap:12, pad:16, bg:#FFFFFF, r:12]{#N_title, #N_btn}
  #N_btn:BTN[w:140, h:44, r:8, bg:#2563EB]{#N_lbl} @tap->RUN(#ACT_save)
  ```

### 2. Una Sola Forma Canónica y Cero Hacks ("No Implicit Conventions")
- **Requerido:** Cada concepto del lenguaje tiene exactamente una forma semántica válida.
  - `ROOT` es **únicamente** el nodo raíz del árbol UI. Nunca se debe obligar a usar `ROOT` como tarjeta o diálogo; `FLEX` debe soportar estilo básico de contenedor (`pad`, `bg`, `r`, `w`, `h`, `max_w`, `grow`).
  - `bool` es estricto (`true` / `false`) para condiciones `if`, `MODAL`, `SW` y flags.
  - Todos los IDs nuevos en ejemplos, plantillas y código generado deben ser **semánticos** (`#N_btn_save`, `#S_total`, `#M_Expense`, `#API_create`), nunca índices opacos (`#N17`, `#S4`).
- **Prohibido:** Coerciones silenciosas "truthy" (`0`/`1` como `bool`), atajos sin validar o sobrecargar la semántica de una primitiva para cubrir una carencia de otra.

### 3. Separación Estricta: Estado Fuente (`#S`), Estado Derivado (`#C`) y Acciones (`#ACT`)
- **Requerido:**
  - `#S_<id>`: estado mutable fuente (persistido en dispositivo cuando aplique).
  - `#C_<id>`: señal computada/derivada de solo lectura (`#C_pct:f64 = #S_left * 100 / #S_total`), recalculada automáticamente al cambiar cualquiera de sus dependencias. Evita que el agente olvide recalcular valores derivados en múltiples botones.
  - `#ACT_<id>`: acción nombrada reutilizable con secuencia ordenada de operaciones (`#ACT_reset { #S_running=false; #S_left=#S_total }`), invocable con `RUN(#ACT_reset)`.
  - Bloques atómicos en guardas de eventos: `@tick if #S_running && #S_left == 0 -> { BEEP(); NOTIFY(...); #S_alarm=true; #S_running=false }`, eliminando la repetición de la misma guarda en N líneas y los bugs por orden de mutación.
- **Prohibido:** Diseñar APIs o patrones que obliguen al agente a copiar/pegar la misma secuencia de asignaciones o la misma guarda `if` en varios nodos.
- **Nota de lexer:** Ningún prefijo de nodo debe poder colisionar con literales `#RGB`/`#RRGGBB` (por ejemplo, `#C_pct` o `#ACT_reset` nunca colisionan; el lexer debe distinguir explícitamente tags de nodo vs colores hexadecimales).

### 4. Tipado Estático Total en el Núcleo (Cero Agujeros `map<str,any>` en Primitivas)
- **Requerido:** Toda primitiva del lenguaje y todo módulo `#EXT` debe tener un esquema verificable en tiempo de compilación por `aion-checker`.
  - Los comandos de `CANVAS` (`rect`, `circle`, `arc`, `line`, `path`, `text`, `pixel`, `pixels`) deben validarse estáticamente (campos permitidos, requeridos y tipos), reportando errores JSON con `expected`/`found` ante claves inexistentes (ej. `radius` en vez de `r`).
  - Cualquier función de `aion/std` debe estar tipada en `aion-checker` (aridad, tipos de argumento y tipo de retorno).
- **Prohibido:** Introducir nuevas primitivas que dependan de diccionarios dinámicos no verificados (`map<str,any>`) donde un typo de clave falle silenciosamente en runtime.

### 5. Ergonomía MCP Primero: `file_path`, Parches en Sintaxis AION y Cero AST Crudo Obligatorio
- **Requerido:**
  - Todas las herramientas MCP que operan sobre programas (`aion_check`, `aion_patch`, `aion_layout_tree`, `aion_query`, `aion_sim`, `aion_build_*`) **deben aceptar `file_path` (preferido)** además de `source` inline, resolviendo `#USE` relativos al archivo en disco.
  - `aion_patch` **debe soportar operaciones declarativas de alto nivel en sintaxis AION**, no solo el AST JSON interno de Rust:
    - `UPSERT`: parsea un nodo en sintaxis AION (`code: "#N_btn:BTN[...]{...}"`) y lo inserta o reemplaza por `#ID`.
    - `SET_PROP`: actualiza una propiedad específica de un nodo UI o servidor sin reescribir el nodo entero.
    - `DEL`: elimina un nodo por `#ID`.
    - Operaciones sobre eventos deben respetar múltiples handlers del mismo evento (por índice o reemplazo explícito de lista, nunca sobrescribiendo silenciosamente el primer `@tap`).
  - Mantener compatibilidad con los `PatchOp` estructurales existentes (`ADD`, `PATCH`, `DEL`).
- **Prohibido:** Obligar al agente a serializar structs internos de Rust (`Span`, tags `serde` internos) para realizar una edición común o a reenviar archivos completos de miles de líneas en cada llamada MCP.

### 6. Una Sola Fuente de Verdad para la Especificación (Cero Deriva Compilador ↔ Docs)
- **Requerido:**
  - La especificación devuelta por `aion_spec` en MCP, el catálogo de primitivas de `aion-checker`, el schema ABI (`schema.json` / `scehma.json`) y la referencia de `SKILL.md` deben mantenerse sincronizados con el compilador.
  - Preferir una tabla/registro único en Rust que alimente tanto la validación como la salida de `aion_spec` (y un test automatizado que verifique que todas las primitivas y herramientas MCP registradas aparecen en `aion_spec`).
- **Prohibido:** Agregar una primitiva, evento, función `aion/std` o herramienta MCP sin actualizar en el mismo cambio su definición en el catálogo único, `aion_spec`, tests y `SKILL.md`.

### 7. Visibilidad de Grafo y Verificación de Comportamiento Headless en MCP
- **Requerido:** El servidor MCP debe darle al agente observabilidad completa sin depender de inspección visual humana ni de leer archivos gigantes enteros:
  - `aion_query`: consultas estructuradas del grafo (`summary`, `refs` de un `#ID`, `subtree` de un nodo raíz/pantalla, `orphans` no referenciados).
  - `aion_sim`: simulador determinista headless de estado y eventos (`init`, `tap`, `change`, `tick`, `nav`, `run`) con `assert` sobre señales `#S`/`#C`, validando la lógica de negocio en milisegundos.
  - Diagnósticos con `suggested_patch` estructurado siempre que la corrección sea determinista (`E_MISSING_ERR_HANDLER`, `E_UI_OVERFLOW`, campo desconocido).
- **Prohibido:** Agregar características de comportamiento en runtime que no puedan probarse de forma determinista y headless.

### 8. Modularidad Plana y Escalabilidad Sin Colisión de IDs (`#CMP`)
- **Requerido:**
  - Conservar el principio de grafo plano (cero anidamiento profundo) en los archivos `.aion`.
  - Para reutilización real a escala, soportar componentes/plantillas planas parametrizadas (`#CMP_<Nombre>(params...) { ... }`) que el compilador expanda con prefijado determinista de IDs internos, evitando colisiones de `#N_*` al instanciar el mismo componente varias veces en una pantalla.
  - Mantener las 16 primitivas visuales congeladas de `aion-ui` (ver [ARCHITECTURE.md](./ARCHITECTURE.md)); cualquier widget compuesto debe construirse con `#CMP` / `#USE` o como widget nativo `#EXT`.

---

## Checklist Obligatoria Antes de Aceptar Cualquier Cambio

Todo agente o desarrollador que modifique AION debe verificar cada punto antes de dar por terminada una tarea:

- [ ] **¿Mantiene cero anidamiento profundo y una sola forma canónica?** (Reglas 1 y 2)
- [ ] **¿Evita tuplas posicionales nuevas o claves ambiguas?** (Regla 1)
- [ ] **¿Está 100% verificado estáticamente por `aion-checker` con diagnóstico JSON + `fix_hint`?** (Regla 4)
- [ ] **¿Funciona con `file_path` en MCP y con parches incrementales sin AST crudo?** (Regla 5)
- [ ] **¿`aion_spec`, `SKILL.md`, `ARCHITECTURE.md` y el compilador coinciden exactamente?** (Regla 6)
- [ ] **¿Es verificable de forma headless (`aion_check`, `aion_layout_tree`, `aion_sim` / `cargo test --workspace`)?** (Regla 7)
- [ ] **¿Pasa `cargo test --workspace` con 0 fallos y 0 regresiones?**

---

## Plan de Implementación de Mejoras AI-First

### Fase A — Ergonomía MCP y Parches [COMPLETADO]
- [x] Aceptar `file_path` (con resolución de `#USE`) además de `source` en `aion_check`, `aion_patch`, `aion_layout_tree`, `aion_build_*`.
- [x] Agregar parches de alto nivel en sintaxis AION (`UPSERT`, `SET_PROP`, `APPEND_EVENT`, `REPLACE_EVENTS`) en `aion-ast` / `aion-cli` y corregir `UpsertUiEvent` para preservar múltiples handlers por evento.
- [x] Centralizar la especificación de primitivas/eventos/std_fns (`aion_ast::spec`) para que `aion_spec` esté 100% sincronizado (16 primitivas exactas + test de paridad).
- [x] Agregar campo opcional `suggested_patch` en `Diagnostic` para errores deterministas (`E_MISSING_ERR_HANDLER`, `E_UI_OVERFLOW`).

### Fase B — Ergonomía del Lenguaje Core [COMPLETADO]
- [x] Soportar argumentos clave-valor en widgets UI (`w:`, `h:`, `r:`, `bg:`, `pad:`, `gap:`, `dir:`, `justify:`, `align:`, `scroll:`, `grow:`, `max_w:`, etc.) manteniendo compatibilidad hacia atrás con posicionales.
- [x] Agregar soporte de estilo de contenedor en `FLEX` (`pad`, `pad_x`, `pad_y`, `bg`, `r`, `w`, `h`, `max_w`, `grow`) eliminando la necesidad de usar `ROOT` como tarjeta.
- [x] Implementar señales computadas (`#C_<id>:type = expr`) y acciones nombradas (`#ACT_<id> { ... }` + `RUN(#ACT_<id>)`).
- [x] Soportar bloques atómicos en guardas de eventos (`@event if <cond> -> { stmt1; stmt2 }`).
- [x] Validar estáticamente comandos de `CANVAS` y tipado booleano estricto (`SW`, `MODAL`, guardas `if`) en `aion-checker`.

### Fase C — Escalabilidad y Verificación Autónoma [COMPLETADO]
- [x] Implementar herramienta MCP `aion_query` (`summary`, `refs`, `subtree`, `orphans`).
- [x] Implementar herramienta MCP `aion_sim` (simulación headless determinista de eventos y `assert` sobre señales `#S`/`#C`).
- [x] Implementar componentes planos parametrizados `#CMP_<Nombre>(...)` con expansión/scoping determinista de IDs.
