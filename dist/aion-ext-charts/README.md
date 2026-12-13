# `aion/charts@1.0.0`

Librería externa de gráficas interactivas para AION inspirada en [`fl_chart`](https://pub.dev/packages/fl_chart).

## Widgets disponibles

| Widget | Descripción | Propiedades opcionales principales |
| :--- | :--- | :--- |
| `charts.LineChart` | Gráfica de líneas / área con curvas Bézier y relleno degradado | `color`, `curved`, `fill`, `show_grid`, `show_dots`, `show_axes`, `bg`, `title` |
| `charts.BarChart` | Gráfica de barras verticales redondeadas con colores por barra | `color`, `bar_width`, `radius`, `show_grid`, `show_values`, `bg`, `title` |
| `charts.PieChart` | Gráfica de pastel o dona (`donut:true`) con porcentajes y leyenda | `donut`, `show_labels`, `show_legend`, `bg`, `title` |
| `charts.ScatterChart` | Gráfica de dispersión X/Y con radio configurable | `color`, `dot_radius`, `show_grid`, `bg`, `title` |
| `charts.RadarChart` | Gráfica de radar / telaraña con niveles concéntricos | `color`, `ticks`, `bg`, `title` |

## Ejemplo de uso

```aion
#EXT:charts = "aion/charts@1.0.0"

#M_Bar:Bar{ label:str, value:f64, color:str }
#S_sales:list<#M_Bar> = [
  { label:"Ene", value:42, color:"#2563EB" },
  { label:"Feb", value:68, color:"#3B82F6" },
  { label:"Mar", value:55, color:"#0EA5E9" }
]

#N_bar:charts.BarChart[w:340, h:220, data:#S_sales, radius:6, show_grid:true, show_values:true, title:"Ventas Mensuales"]{}
```
