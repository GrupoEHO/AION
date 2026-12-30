use std::fmt::Write;

use crate::ast::{
    ApiOutput, BinaryOp, ErrAction, EventAction, EventHandler, Expr, ExprKind, FlatNode,
    FlowControl, HttpMethod, NodeKind, Program, PropValue, Stmt, UiArg, UiBody,
};

/// Formats a flat-graph [`Program`] into canonical, human- and AI-readable `.aion` source code.
pub fn format_program(program: &Program) -> String {
    let mut out = String::new();
    for (idx, node) in program.nodes.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        format_flat_node(node, &mut out);
    }
    if !out.ends_with('\n') && !out.is_empty() {
        out.push('\n');
    }
    out
}

/// Formats a single [`FlatNode`] into canonical `.aion` syntax.
pub fn format_node(node: &FlatNode) -> String {
    let mut out = String::new();
    format_flat_node(node, &mut out);
    out
}

pub fn format_flat_node(node: &FlatNode, out: &mut String) {
    match &node.kind {
        NodeKind::Cfg(cfg) => {
            let vars: Vec<String> = cfg
                .vars
                .iter()
                .map(|v| {
                    if v.ty == crate::types::AionType::Str {
                        v.name.clone()
                    } else {
                        format!("{}:{}", v.name, v.ty)
                    }
                })
                .collect();
            let _ = write!(out, "{}:{}{{{}}}", node.id, cfg.kind, vars.join(", "));
        }
        NodeKind::Ext(ext) => {
            let _ = write!(out, "#EXT:{} = \"{}\"", ext.alias, ext.raw_spec);
        }
        NodeKind::Use(u) => {
            if u.deferred {
                let alias = u.namespace.as_deref().unwrap_or("mod");
                let _ = write!(out, "#USE_DEFERRED:{alias} {}", escape_str(&u.path));
                if let Some(entry) = &u.entry {
                    let _ = write!(out, " entry:{entry}");
                }
                if !u.depends.is_empty() {
                    let _ = write!(out, " depends:[{}]", u.depends.join(", "));
                }
            } else if let Some(ns) = &u.namespace {
                let _ = write!(out, "#USE:{ns} {}", escape_str(&u.path));
            } else {
                let _ = write!(out, "#USE {}", escape_str(&u.path));
            }
        }
        NodeKind::Srv(srv) => {
            let props: Vec<String> = srv
                .props
                .iter()
                .map(|p| format!("{}:{}", p.key, format_prop_value(&p.value)))
                .collect();
            let _ = write!(out, "{}:{}[{}]", node.id, srv.protocol, props.join(", "));
        }
        NodeKind::Mw(mw) => {
            let _ = writeln!(out, "{}:{}({}) {{", node.id, mw.kind, mw.ctx_param);
            for stmt in &mw.body {
                out.push_str("  ");
                format_stmt(stmt, out);
                out.push('\n');
            }
            out.push('}');
        }
        NodeKind::Enum(e) => {
            let _ = write!(out, "{}:ENUM{{{}}}", node.id, e.variants.join(", "));
        }
        NodeKind::Model(m) => {
            let fields: Vec<String> = m.fields.iter().map(format_field_def).collect();
            let _ = write!(out, "{}:{}{{{}}}", node.id, m.name, fields.join(", "));
        }
        NodeKind::Api(api) => {
            let method = match api.method {
                HttpMethod::Get => "GET",
                HttpMethod::Post => "POST",
                HttpMethod::Put => "PUT",
                HttpMethod::Patch => "PATCH",
                HttpMethod::Delete => "DELETE",
            };
            let mut bracket_items = vec![escape_str(&api.path)];
            for mw in &api.middlewares {
                bracket_items.push(mw.to_string());
            }
            for prop in &api.props {
                bracket_items.push(format!("{}:{}", prop.key, format_prop_value(&prop.value)));
            }
            let _ = write!(
                out,
                "{}:{}.{}[{}]",
                node.id,
                api.srv_ref,
                method,
                bracket_items.join(", ")
            );
            if !api.input_fields.is_empty() {
                let ins: Vec<String> = api.input_fields.iter().map(format_field_def).collect();
                let _ = write!(out, " IN{{{}}}", ins.join(", "));
            }
            if let Some(output) = &api.output {
                match output {
                    ApiOutput::ModelRef(id) => {
                        let _ = write!(out, " OUT{{{id}}}");
                    }
                    ApiOutput::Fields(fields) => {
                        let fs: Vec<String> = fields
                            .iter()
                            .map(|f| format!("{}:{}", f.name, f.ty))
                            .collect();
                        let _ = write!(out, " OUT{{{}}}", fs.join(", "));
                    }
                    ApiOutput::Type(ty) => {
                        let _ = write!(out, " OUT{{{ty}}}");
                    }
                }
            }
            out.push_str(" {\n");
            for stmt in &api.body {
                out.push_str("  ");
                format_stmt(stmt, out);
                out.push('\n');
            }
            out.push('}');
        }
        NodeKind::Fn(f) => {
            let params: Vec<String> = f
                .params
                .iter()
                .map(|p| format!("{}:{}", p.name, p.ty))
                .collect();
            let _ = writeln!(out, "{}({}) -> {} {{", node.id, params.join(", "), f.ret_ty);
            for stmt in &f.body {
                out.push_str("  ");
                format_stmt(stmt, out);
                out.push('\n');
            }
            out.push('}');
        }
        NodeKind::Job(job) => {
            let props: Vec<String> = job
                .props
                .iter()
                .map(|p| format!("{}:{}", p.key, format_prop_value(&p.value)))
                .collect();
            let _ = writeln!(out, "{}:{}[{}] {{", node.id, job.kind, props.join(", "));
            for stmt in &job.body {
                out.push_str("  ");
                format_stmt(stmt, out);
                out.push('\n');
            }
            out.push('}');
        }
        NodeKind::Task(task) => {
            let props: Vec<String> = task
                .props
                .iter()
                .map(|p| format!("{}:{}", p.key, format_prop_value(&p.value)))
                .collect();
            let _ = writeln!(out, "{}:{}[{}] {{", node.id, task.kind, props.join(", "));
            for stmt in &task.body {
                out.push_str("  ");
                format_stmt(stmt, out);
                out.push('\n');
            }
            out.push('}');
        }
        NodeKind::Signal(sig) => {
            let _ = write!(out, "{}:{} = ", node.id, sig.ty);
            format_expr(&sig.init, out);
            if sig.persist {
                out.push_str(" @persist");
            }
            if sig.sensitive {
                out.push_str(" @sensitive");
            }
        }
        NodeKind::Computed(comp) => {
            let _ = write!(out, "{}:{} = ", node.id, comp.ty);
            format_expr(&comp.expr, out);
        }
        NodeKind::Action(act) => {
            if act.params.is_empty() {
                let _ = write!(out, "{} {{ ", node.id);
            } else {
                let params: Vec<String> = act.params.iter().map(format_field_def).collect();
                let _ = write!(out, "{}({}) {{ ", node.id, params.join(", "));
            }
            for (i, a) in act.actions.iter().enumerate() {
                if i > 0 {
                    out.push_str("; ");
                }
                format_event_action(a, out);
            }
            out.push_str(" }");
        }
        NodeKind::Component(cmp) => {
            let params: Vec<String> = cmp
                .params
                .iter()
                .map(|p| match &p.default {
                    Some(def) => format!("{}:{} = {}", p.name, p.ty, format_ui_arg(def)),
                    None => format!("{}:{}", p.name, p.ty),
                })
                .collect();
            let _ = writeln!(out, "{}({}) {{", node.id, params.join(", "));
            for inner in &cmp.nodes {
                out.push_str("  ");
                format_flat_node(inner, out);
                out.push('\n');
            }
            out.push('}');
        }
        NodeKind::Theme(theme) => {
            if let Some(mode) = &theme.mode_signal {
                let _ = write!(out, "{}[mode:{mode}]{{", node.id);
            } else {
                let _ = write!(out, "{}{{", node.id);
            }
            let toks: Vec<String> = theme
                .tokens
                .iter()
                .map(|t| match &t.dark {
                    Some(d) => format!("{}:{} | {}", t.name, t.light, d),
                    None => format!("{}:{}", t.name, t.light),
                })
                .collect();
            let _ = write!(out, "{}}}", toks.join(", "));
        }
        NodeKind::Test(t) => {
            if t.props.is_empty() {
                let _ = writeln!(out, "{}:{} {{", node.id, t.kind);
            } else {
                let props: Vec<String> = t
                    .props
                    .iter()
                    .map(|p| format!("{}:{}", p.key, format_prop_value(&p.value)))
                    .collect();
                let _ = writeln!(out, "{}:{}[{}] {{", node.id, t.kind, props.join(", "));
            }
            for step in &t.steps {
                out.push_str("  ");
                match step {
                    crate::ast::TestStmt::Tap { node, index, .. } => {
                        if let Some(idx) = index {
                            let _ = writeln!(out, "tap {node}[index:{idx}]");
                        } else {
                            let _ = writeln!(out, "tap {node}");
                        }
                    }
                    crate::ast::TestStmt::Change { node, value, .. } => {
                        let _ = write!(out, "change {node} = ");
                        format_expr(value, out);
                        out.push('\n');
                    }
                    crate::ast::TestStmt::Tick { count, .. } => {
                        if *count == 1 {
                            out.push_str("tick\n");
                        } else {
                            let _ = writeln!(out, "tick {count}");
                        }
                    }
                    crate::ast::TestStmt::Nav { target, .. } => {
                        let _ = writeln!(out, "nav {target}");
                    }
                    crate::ast::TestStmt::Run { action, args, .. } => {
                        if args.is_empty() {
                            let _ = writeln!(out, "run {action}");
                        } else {
                            let _ = write!(out, "run {action}(");
                            for (i, a) in args.iter().enumerate() {
                                if i > 0 {
                                    out.push_str(", ");
                                }
                                format_expr(a, out);
                            }
                            out.push_str(")\n");
                        }
                    }
                    crate::ast::TestStmt::Set { signal, value, .. } => {
                        let _ = write!(out, "set {signal} = ");
                        format_expr(value, out);
                        out.push('\n');
                    }
                    crate::ast::TestStmt::MockExt {
                        target,
                        value,
                        once,
                        ..
                    } => {
                        if *once {
                            let _ = write!(out, "provide ext_once {} => ", escape_str(target));
                        } else {
                            let _ = write!(out, "provide ext {} => ", escape_str(target));
                        }
                        format_expr(value, out);
                        out.push('\n');
                    }
                    crate::ast::TestStmt::ProvideClock { value, .. } => {
                        out.push_str("provide clock ");
                        format_expr(value, out);
                        out.push('\n');
                    }
                    crate::ast::TestStmt::ProvideFs { path, content, .. } => {
                        let _ = write!(out, "provide fs {} => ", escape_str(path));
                        format_expr(content, out);
                        out.push('\n');
                    }
                    crate::ast::TestStmt::ProvideEnv { key, value, .. } => {
                        let _ = write!(out, "provide env {} => ", escape_str(key));
                        format_expr(value, out);
                        out.push('\n');
                    }
                    crate::ast::TestStmt::Forall { vars, .. } => {
                        let formatted: Vec<String> = vars.iter().map(format_field_def).collect();
                        let _ = writeln!(out, "forall {}", formatted.join(", "));
                    }
                    crate::ast::TestStmt::Assert { expr, .. } => {
                        out.push_str("assert ");
                        format_expr(expr, out);
                        out.push('\n');
                    }
                    crate::ast::TestStmt::ApiCall {
                        method,
                        path,
                        payload,
                        headers,
                        expect_status,
                        ..
                    } => {
                        let m = match method {
                            HttpMethod::Get => "GET",
                            HttpMethod::Post => "POST",
                            HttpMethod::Put => "PUT",
                            HttpMethod::Patch => "PATCH",
                            HttpMethod::Delete => "DELETE",
                        };
                        let _ = write!(out, "call {m} {}", escape_str(path));
                        if let Some(p) = payload {
                            out.push(' ');
                            format_expr(p, out);
                        }
                        if let Some(h) = headers {
                            out.push_str(" headers ");
                            format_expr(h, out);
                        }
                        let _ = writeln!(out, " => status {expect_status}");
                    }
                }
            }
            out.push('}');
        }
        NodeKind::Ui(ui) => {
            // Canonical form: base primitives always use explicit `key:value` arguments
            // (DESIGN_GUIDELINES.md, Rule 1). Legacy positional args are converted here.
            let canonical_args = crate::canonical::canonical_ui_args(ui);
            let args: Vec<String> = canonical_args.iter().map(format_ui_arg).collect();
            let _ = write!(out, "{}:{}[{}]", node.id, ui.widget, args.join(", "));
            match &ui.body {
                UiBody::Empty => out.push_str("{}"),
                UiBody::Children(ch) => {
                    let list: Vec<&str> = ch.iter().map(|c| c.as_str()).collect();
                    let _ = write!(out, "{{{}}}", list.join(", "));
                }
                UiBody::Text { template, .. } => {
                    let _ = write!(out, "{{{}}}", escape_str(template));
                }
                UiBody::Options(opts) => {
                    let quoted: Vec<String> = opts.iter().map(|s| escape_str(s)).collect();
                    let _ = write!(out, "{{{}}}", quoted.join(", "));
                }
            }
            for ev in &ui.events {
                out.push(' ');
                format_event_handler(ev, out);
            }
        }
    }
}

fn format_prop_value(v: &PropValue) -> String {
    match v {
        PropValue::Int(n) => n.to_string(),
        PropValue::Float(f) => format_float(*f),
        PropValue::Bool(b) => if *b { "on" } else { "off" }.to_string(),
        PropValue::Str(s) => escape_str(s),
        PropValue::Ident(s) => s.clone(),
        PropValue::List(items) => {
            let inner: Vec<String> = items.iter().map(format_prop_value).collect();
            format!("[{}]", inner.join(", "))
        }
        PropValue::Map(entries) => {
            let inner: Vec<String> = entries
                .iter()
                .map(|(k, val)| format!("{}: {}", escape_str(k), format_prop_value(val)))
                .collect();
            format!("{{{}}}", inner.join(", "))
        }
    }
}

fn format_ui_arg(a: &UiArg) -> String {
    match a {
        UiArg::Int(n) => n.to_string(),
        UiArg::Float(f) => format_float(*f),
        UiArg::Percent(p) => {
            if (*p - p.round()).abs() < f64::EPSILON {
                format!("{}%", *p as i64)
            } else {
                format!("{p}%")
            }
        }
        UiArg::Bool(b) => if *b { "true" } else { "false" }.to_string(),
        UiArg::HexColor(c) => c.clone(),
        UiArg::Ident(s) => s.clone(),
        UiArg::Str(s) => escape_str(s),
        UiArg::NodeRef(id) => id.to_string(),
        UiArg::ThemeToken(tok) => format!("theme.{tok}"),
        UiArg::Expr(e) => {
            let mut s = String::new();
            format_expr(e, &mut s);
            s
        }
        UiArg::Named { key, value } => format!("{key}:{}", format_ui_arg(value)),
    }
}

fn format_event_handler(ev: &EventHandler, out: &mut String) {
    if let Some(combo) = ev.event.strip_prefix("key:") {
        let canonical = crate::spec::normalize_key_combo(combo).unwrap_or_else(|_| combo.to_string());
        let _ = write!(out, "@key<{canonical}>");
    } else {
        let _ = write!(out, "@{}", ev.event);
    }
    if let Some(g) = &ev.guard {
        out.push_str(" if ");
        format_expr(g, out);
        out.push(' ');
    }
    out.push_str("->");
    format_event_action(&ev.action, out);
}

fn format_event_action(action: &EventAction, out: &mut String) {
    match action {
        EventAction::Call { api, payload, bind } => {
            let _ = write!(out, "CALL({api},");
            format_expr(payload, out);
            out.push(')');
            if let Some(assign) = bind {
                let _ = write!(out, "=>{signal}=", signal = assign.signal);
                format_expr(&assign.value, out);
            }
        }
        EventAction::Toast { message } => {
            out.push_str("TOAST(");
            format_expr(message, out);
            out.push(')');
        }
        EventAction::Set { signal, value } => {
            let _ = write!(out, "{signal}=");
            format_expr(value, out);
        }
        EventAction::Generic { name, args } => {
            let _ = write!(out, "{name}(");
            for (i, a) in args.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                format_expr(a, out);
            }
            out.push(')');
        }
        EventAction::Block { actions } => {
            out.push_str("{ ");
            for (i, a) in actions.iter().enumerate() {
                if i > 0 {
                    out.push_str("; ");
                }
                format_event_action(a, out);
            }
            out.push_str(" }");
        }
        EventAction::For {
            item,
            index,
            iter,
            actions,
        } => {
            out.push_str("for ");
            out.push_str(item);
            if let Some(idx) = index {
                out.push_str(", ");
                out.push_str(idx);
            }
            out.push_str(" in ");
            format_expr(iter, out);
            out.push_str(" { ");
            for (i, a) in actions.iter().enumerate() {
                if i > 0 {
                    out.push_str("; ");
                }
                format_event_action(a, out);
            }
            out.push_str(" }");
        }
        EventAction::Let {
            name,
            mutable,
            value,
        } => {
            if *mutable {
                let _ = write!(out, "let mut {name} = ");
            } else {
                let _ = write!(out, "let {name} = ");
            }
            format_expr(value, out);
        }
        EventAction::AssignLocal { name, value } => {
            let _ = write!(out, "{name} = ");
            format_expr(value, out);
        }
        EventAction::If {
            cond,
            then_actions,
            else_actions,
        } => {
            out.push_str("if ");
            format_expr(cond, out);
            out.push_str(" { ");
            for (i, a) in then_actions.iter().enumerate() {
                if i > 0 {
                    out.push_str("; ");
                }
                format_event_action(a, out);
            }
            out.push_str(" }");
            if let Some(ea) = else_actions {
                out.push_str(" else { ");
                for (i, a) in ea.iter().enumerate() {
                    if i > 0 {
                        out.push_str("; ");
                    }
                    format_event_action(a, out);
                }
                out.push_str(" }");
            }
        }
    }
}

fn format_stmt(stmt: &Stmt, out: &mut String) {
    format_stmt_indent(stmt, out, 1);
}

fn format_stmt_indent(stmt: &Stmt, out: &mut String, indent: usize) {
    let pad = "  ".repeat(indent);
    match stmt {
        Stmt::Let {
            name,
            mutable,
            ty,
            value,
            fallback_err,
            ..
        } => {
            if *mutable {
                let _ = write!(out, "let mut {name}");
            } else {
                let _ = write!(out, "let {name}");
            }
            if let Some(t) = ty {
                let _ = write!(out, ":{t}");
            }
            out.push_str(" = ");
            format_expr(value, out);
            if let Some(err) = fallback_err {
                out.push_str(" ? ");
                format_err_action(err, out);
            }
        }
        Stmt::Assign { name, value, .. } => {
            let _ = write!(out, "{name} = ");
            format_expr(value, out);
        }
        Stmt::If {
            cond,
            then_body,
            else_body,
            ..
        } => {
            out.push_str("if ");
            format_expr(cond, out);
            out.push_str(" {\n");
            for s in then_body {
                let _ = write!(out, "{pad}  ");
                format_stmt_indent(s, out, indent + 1);
                out.push('\n');
            }
            let _ = write!(out, "{pad}}}");
            if let Some(eb) = else_body {
                out.push_str(" else {\n");
                for s in eb {
                    let _ = write!(out, "{pad}  ");
                    format_stmt_indent(s, out, indent + 1);
                    out.push('\n');
                }
                let _ = write!(out, "{pad}}}");
            }
        }
        Stmt::For {
            item,
            index,
            iter,
            body,
            ..
        } => {
            if let Some(idx) = index {
                let _ = write!(out, "for {item}, {idx} in ");
            } else {
                let _ = write!(out, "for {item} in ");
            }
            format_expr(iter, out);
            out.push_str(" {\n");
            for s in body {
                let _ = write!(out, "{pad}  ");
                format_stmt_indent(s, out, indent + 1);
                out.push('\n');
            }
            let _ = write!(out, "{pad}}}");
        }
        Stmt::Break { .. } => out.push_str("break"),
        Stmt::Continue { .. } => out.push_str("continue"),
        Stmt::Expr {
            expr,
            fallback_err,
            flow,
            ..
        } => {
            format_expr(expr, out);
            if let Some(err) = fallback_err {
                out.push_str(" ? ");
                format_err_action(err, out);
            }
            if let Some(fl) = flow {
                out.push_str(" -> ");
                match fl {
                    FlowControl::Next => out.push_str("NEXT"),
                    FlowControl::Ret => out.push_str("RET"),
                    FlowControl::Err(err) => format_err_action(err, out),
                }
            }
        }
    }
}

fn format_err_action(err: &ErrAction, out: &mut String) {
    let _ = write!(out, "ERR({}, ", err.status);
    format_expr(&err.message, out);
    out.push(')');
}

fn format_expr(expr: &Expr, out: &mut String) {
    match &expr.kind {
        ExprKind::Int(n) => {
            let _ = write!(out, "{n}");
        }
        ExprKind::Float(f) => {
            out.push_str(&format_float(*f));
        }
        ExprKind::Str(s) => {
            out.push_str(&escape_str(s));
        }
        ExprKind::Bool(b) => {
            let _ = write!(out, "{b}");
        }
        ExprKind::Null => out.push_str("null"),
        ExprKind::Ident(s) => out.push_str(s),
        ExprKind::NodeRef(id) => out.push_str(id.as_str()),
        ExprKind::Member { object, field } => {
            format_expr(object, out);
            out.push('.');
            out.push_str(field);
        }
        ExprKind::Call { callee, args } => {
            format_expr(callee, out);
            out.push('(');
            for (i, a) in args.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                format_expr(a, out);
            }
            out.push(')');
        }
        ExprKind::Object(entries) => {
            out.push('{');
            for (i, (k, v)) in entries.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                if is_ident_or_dollar(k) {
                    out.push_str(k);
                } else {
                    out.push_str(&escape_str(k));
                }
                out.push(':');
                format_expr(v, out);
            }
            out.push('}');
        }
        ExprKind::List(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                format_expr(item, out);
            }
            out.push(']');
        }
        ExprKind::Binary { op, left, right } => {
            let op_str = match op {
                BinaryOp::Add => "+",
                BinaryOp::Sub => "-",
                BinaryOp::Mul => "*",
                BinaryOp::Div => "/",
                BinaryOp::Mod => "%",
                BinaryOp::Eq => "==",
                BinaryOp::Ne => "!=",
                BinaryOp::Lt => "<",
                BinaryOp::Le => "<=",
                BinaryOp::Gt => ">",
                BinaryOp::Ge => ">=",
                BinaryOp::And => "&&",
                BinaryOp::Or => "||",
                BinaryOp::Coalesce => "??",
            };
            format_expr(left, out);
            let _ = write!(out, " {op_str} ");
            format_expr(right, out);
        }
        ExprKind::Not(inner) => {
            out.push('!');
            format_expr(inner, out);
        }
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            format_expr(cond, out);
            out.push_str(" ? ");
            format_expr(then_expr, out);
            out.push_str(" : ");
            format_expr(else_expr, out);
        }
    }
}

fn format_field_def(f: &crate::ast::FieldDef) -> String {
    if f.constraints.is_empty() {
        format!("{}:{}", f.name, f.ty)
    } else {
        let cs: Vec<String> = f
            .constraints
            .iter()
            .map(|c| {
                let mut val = String::new();
                format_expr(&c.value, &mut val);
                format!("{}:{}", c.key, val)
            })
            .collect();
        format!("{}:{}[{}]", f.name, f.ty, cs.join(", "))
    }
}

fn format_float(f: f64) -> String {
    let s = f.to_string();
    if s.contains('.') {
        s
    } else {
        format!("{s}.0")
    }
}

fn is_ident_or_dollar(s: &str) -> bool {
    if let Some(rest) = s.strip_prefix('$') {
        !rest.is_empty()
            && rest
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
    } else {
        let mut chars = s.chars();
        match chars.next() {
            Some(first) if first.is_ascii_alphabetic() || first == '_' => {
                chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
            }
            _ => false,
        }
    }
}

fn escape_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}
