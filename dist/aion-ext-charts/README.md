# `aion/charts@1.0.0`

Librería externa de gráficas para AION inspirada en `fl_chart`, con soporte nativo multiplataforma (Web, Desktop, Android y iOS).

## Widgets disponibles

| Widget | Descripción | Propiedades opcionales |
| :--- | :--- | :--- |
| `charts.LineChart` | Gráfica de líneas / área con curvas Bézier y relleno degradado | `color`, `curved`, `fill`, `show_grid`, `show_dots`, `show_axes`, `bg`, `title` |
| `charts.AreaChart` | Gráfica de área suave con degradado vertical y puntos | `color`, `curved`, `show_grid`, `show_dots`, `bg`, `title` |
| `charts.BarChart` | Gráfica de barras verticales redondeadas con colores por barra | `color`, `bar_width`, `radius`, `show_grid`, `show_values`, `bg`, `title` |
| `charts.HorizontalBarChart` | Gráfica de barras horizontales para rankings y comparativas | `color`, `bar_height`, `radius`, `show_grid`, `show_values`, `bg`, `title` |
| `charts.PieChart` | Gráfica de pastel (o dona con `donut:true`) con porcentajes y leyenda | `donut`, `show_labels`, `show_legend`, `bg`, `title` |
| `charts.DonutChart` | Gráfica de dona/anillo con total o etiqueta central y leyenda | `center_text`, `show_labels`, `show_legend`, `bg`, `title` |
| `charts.GaugeChart` | Medidor radial semicircular (velocímetro / KPI) | `max`, `color`, `track`, `unit`, `bg`, `title` |
| `charts.ScatterChart` | Gráfica de dispersión / burbujas X/Y con radio configurable | `color`, `dot_radius`, `show_grid`, `bg`, `title` |
| `charts.RadarChart` | Gráfica de radar / telaraña con niveles concéntricos | `color`, `ticks`, `bg`, `title` |
| `charts.SparklineChart` | Minigráfica compacta de tendencia sin ejes (ideal para tarjetas KPI) | `color`, `curved`, `fill`, `bg` |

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
#N_bar:charts.BarChart[w:340, h:220, data:#S_sales, radius:6, show_grid:true, show_values:true, title:"Ventas Mensuales"]{}
```
