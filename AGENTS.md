# Reglas Obligatorias para Agentes en el Repositorio AION

Antes de proponer o aplicar cualquier cambio en este repositorio (gramática, AST, lexer/parser, checker, runtimes, generadores web/android/ios, CLI, servidor MCP, plugins `#EXT` o documentación):

1. **Lee y respeta obligatoriamente [DESIGN_GUIDELINES.md](./DESIGN_GUIDELINES.md)** y [ARCHITECTURE.md](./ARCHITECTURE.md). Ningún cambio puede violar las 8 reglas AI-First ni el congelamiento de las 16 primitivas base de `aion-ui`.
2. **Fuente única de verdad:** Si agregas o modificas primitivas, eventos, funciones `aion/std`, diagnósticos o herramientas MCP, actualiza en el mismo cambio `aion_spec`, `.agents/skills/aion-language/SKILL.md` (y el archivo correspondiente en `.agents/skills/aion-language/references/`), y los tests correspondientes.
3. **Cero regresiones:** Ejecuta `cargo test --workspace` después de cada cambio en Rust y verifica que todos los tests pasen (0 failed).
4. **Aislamiento de dependencias:** Mantén `aion-runtime-net` y `aion-runtime-ui` agnósticos a proveedores; toda integración externa va en crates separados implementando `ExtPlugin` (`aion-ext`).
5. **Idioma y consistencia:** Mantén diagnósticos del compilador en JSON estructurado con `node_id`, `expected`, `found`, `fix_hint` (y `suggested_patch` cuando sea determinista).
