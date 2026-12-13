# `aion/charts@1.0.0`

Librería externa de gráficas para AION inspirada en `fl_chart`, con soporte nativo multiplataforma (**Web, Desktop, Android e iOS**).

Todos los textos (títulos, ejes, etiquetas de categoría, porcentajes, valores y leyendas) se renderizan como nodos **`TXT` reales** (`<span class="aion-txt">` sobre `<canvas>` en Web/Desktop, `Text` nativo en iOS y `TextView`/`Canvas` en Android) y pueden mostrarse, ocultarse o personalizarse de forma independiente.

## Widgets disponibles

| Widget | Descripción | Propiedades específicas |
| :--- | :--- | :--- |
| `charts.LineChart` | Gráfica de líneas / área con curvas Bézier y relleno degradado | `color`, `curved`, `fill`, `show_grid`, `show_dots` |
| `charts.AreaChart` | Gráfica de área suave con degradado vertical y puntos | `color`, `curved`, `show_grid`, `show_dots` |
| `charts.BarChart` | Gráfica de barras verticales redondeadas con colores por barra | `color`, `bar_width`, `radius`, `show_grid` |
| `charts.HorizontalBarChart` | Gráfica de barras horizontales para rankings y comparativas | `color`, `bar_height`, `radius`, `show_grid` |
| `charts.PieChart` | Gráfica de pastel (o dona con `donut:true`) con porcentajes y leyenda | `donut`, `show_legend` |
| `charts.DonutChart` | Gráfica de dona/anillo con total o etiqueta central y leyenda | `center_text`, `show_legend` |
| `charts.GaugeChart` | Medidor radial semicircular (velocímetro / KPI) | `value`, `max`, `color`, `track`, `unit` |
| `charts.ScatterChart` | Gráfica de dispersión / burbujas X/Y con radio configurable (`r`/`size`) | `color`, `dot_radius`, `show_grid` |
| `charts.RadarChart` | Gráfica de radar / telaraña con niveles concéntricos | `color`, `ticks` |
| `charts.SparklineChart` | Minigráfica compacta de tendencia sin ejes (ideal para tarjetas KPI) | `color`, `curved`, `fill` |

## Propiedades comunes de etiquetas `TXT` y apariencia

| Propiedad | Tipo | Defecto | Descripción |
| :--- | :--- | :--- | :--- |
| `title` | `str` | — | Título de la gráfica |
| `show_title` | `bool` | `true` | Muestra u oculta el título `TXT` |
| `show_axes` | `bool` | `true` | Muestra u oculta las etiquetas numéricas de los ejes (con margen automático sin recortes) |
| `show_labels` | `bool` | `true` | Muestra u oculta etiquetas de categorías, porcentajes o ejes de radar |
| `show_values` | `bool` | `true` | Muestra u oculta los valores sobre barras, centro de `DonutChart` o valor de `GaugeChart` |
| `show_legend` | `bool` | `false` | Muestra u oculta la leyenda en `PieChart` / `DonutChart` |
| `label_color` | `str` | `#64748B` | Color de las etiquetas `TXT` |
| `label_size` | `f64` | `10` | Tamaño de fuente (px) de las etiquetas `TXT` |
| `bg` | `str` | `#FFFFFF` | Color de fondo de la tarjeta de la gráfica |

## Ejemplo rápido

```aion
#EXT:charts = "aion/charts@1.0.0"

#M_Bar:Bar{ label:str, value:f64, color:str }
#S_sales:list<#M_Bar> = [
  { label:"Ene", value:42, color:"#2563EB" },
  { label:"Feb", value:68, color:"#10B981" },
  { label:"Mar", value:55, color:"#F59E0B" }
]

#N_root:ROOT[w:100%, h:100%, bg:#F8FAFC]{#N_bar}
#N_bar:charts.BarChart[w:340, h:220, data:#S_sales, radius:6, show_grid:true, show_axes:true, show_labels:true, show_values:true, label_color:#334155, label_size:11, title:"Ventas Mensuales"]{}
```

Ver el demo completo con los 10 tipos de gráficas en [`examples/charts_demo.aion`](../../examples/charts_demo.aion).
