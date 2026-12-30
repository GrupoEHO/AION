#![allow(unused_imports)]
use std::collections::{BTreeMap, HashMap, HashSet};

use aion_ast::{
    ActionNode, AionType, ApiNode, ApiOutput, BinaryOp, CfgVar, ComputedNode, Diagnostic,
    DiagnosticReport, EnumNode, EventAction, Expr, ExprKind, ExtNode, FieldDef, FlowControl,
    FnNode, JobNode, ModelNode, MwNode, NodeId, NodeKind, NodePrefix, Phase, Program, PropValue,
    SignalNode, Span, SrvNode, Stmt, TaskNode, TestNode, TestStmt, ThemeNode, ThemeToken, UiArg,
    UiBody, UiNode,
};
use aion_ext::{ExtManifest, ExtRegistry};

use super::Checker;
use super::layout_and_security::*;

impl<'a> Checker<'a> {
    pub(super) fn check_stmt(
        &mut self,
        node_id: &str,
        stmt: &Stmt,
        locals: &mut HashMap<String, AionType>,
        mut_locals: &mut HashSet<String>,
        api_ctx: Option<&ApiNode>,
        in_loop: bool,
        expected_ret: Option<&AionType>,
    ) {
        match stmt {
            Stmt::Let {
                name,
                mutable,
                ty,
                value,
                fallback_err,
                span,
            } => {
                let val_ty = self.eval_expr(node_id, value, locals, api_ctx);
                if let Some(annotated) = ty {
                    if val_ty != AionType::Unknown && !val_ty.is_assignable_to(annotated) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_TYPE_MISMATCH",
                                Phase::Checker,
                                format!(
                                    "let `{name}` annotated as `{annotated}`, but expression has type `{val_ty}`"
                                ),
                                *span,
                            )
                            .with_node_id(node_id)
                            .with_expected(annotated.to_string())
                            .with_found(val_ty.to_string()),
                        );
                    }
                    locals.insert(name.clone(), annotated.clone());
                } else {
                    locals.insert(name.clone(), val_ty);
                }
                if *mutable {
                    mut_locals.insert(name.clone());
                }
                if let Some(err) = fallback_err {
                    let msg_ty = self.eval_expr(node_id, &err.message, locals, api_ctx);
                    if msg_ty != AionType::Unknown && !msg_ty.is_assignable_to(&AionType::Str) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_TYPE_MISMATCH",
                                Phase::Checker,
                                format!("ERR message must be `str`, found `{msg_ty}`"),
                                err.message.span,
                            )
                            .with_node_id(node_id),
                        );
                    }
                }
            }
            Stmt::Assign { name, value, span } => {
                let val_ty = self.eval_expr(node_id, value, locals, api_ctx);
                if name.starts_with("#S") {
                    let sig_id = NodeId::new(name.clone());
                    match self.signals.get(&sig_id).copied() {
                        None => {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_UNKNOWN_REF",
                                    Phase::Checker,
                                    format!("cannot assign to undefined signal `{name}` in `{node_id}`"),
                                    *span,
                                )
                                .with_node_id(node_id)
                                .with_expected("defined #S_<id> signal")
                                .with_found(name.clone())
                                .with_fix_hint(format!("Declare `{name}:<type> = <init>` at top level before assigning to it.")),
                            );
                        }
                        Some((sig_node, _)) => {
                            if val_ty != AionType::Unknown
                                && sig_node.ty != AionType::Unknown
                                && !val_ty.is_assignable_to(&sig_node.ty)
                            {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_TYPE_MISMATCH",
                                        Phase::Checker,
                                        format!(
                                            "cannot assign `{val_ty}` to signal `{name}` of type `{}` in `{node_id}`",
                                            sig_node.ty
                                        ),
                                        *span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(sig_node.ty.to_string())
                                    .with_found(val_ty.to_string()),
                                );
                            }
                        }
                    }
                    return;
                }
                match locals.get(name).cloned() {
                    None => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_UNKNOWN_IDENT",
                                Phase::Checker,
                                format!("cannot assign to undefined variable `{name}` in `{node_id}`"),
                                *span,
                            )
                            .with_node_id(node_id)
                            .with_fix_hint(format!("Declare `let mut {name} = ...` before assigning to it.")),
                        );
                    }
                    Some(existing_ty) => {
                        if !mut_locals.contains(name) {
                            let mut diag = Diagnostic::error(
                                "E_IMMUTABLE_VAR",
                                Phase::Checker,
                                format!("cannot reassign immutable variable `{name}` in `{node_id}`"),
                                *span,
                            )
                            .with_node_id(node_id)
                            .with_fix_hint(format!(
                                "Declare `{name}` as mutable: `let mut {name} = ...`."
                            ));
                            if let Some(orig_node) = self
                                .program
                                .nodes
                                .iter()
                                .find(|n| n.id.as_str() == node_id)
                            {
                                let mut fixed_node = orig_node.clone();
                                let patched = match &mut fixed_node.kind {
                                    NodeKind::Api(api) => {
                                        mark_let_mutable_in_stmts(&mut api.body, name)
                                    }
                                    NodeKind::Fn(f) => mark_let_mutable_in_stmts(&mut f.body, name),
                                    NodeKind::Mw(mw) => {
                                        mark_let_mutable_in_stmts(&mut mw.body, name)
                                    }
                                    NodeKind::Job(job) => {
                                        mark_let_mutable_in_stmts(&mut job.body, name)
                                    }
                                    NodeKind::Task(task) => {
                                        mark_let_mutable_in_stmts(&mut task.body, name)
                                    }
                                    _ => false,
                                };
                                if patched {
                                    let mut fixed_code = String::new();
                                    aion_ast::format_flat_node(&fixed_node, &mut fixed_code);
                                    diag = diag.with_suggested_patch(serde_json::json!({
                                        "op": "UPSERT",
                                        "code": fixed_code.trim()
                                    }));
                                }
                            }
                            self.diagnostics.push(diag);
                        }
                        if val_ty != AionType::Unknown
                            && existing_ty != AionType::Unknown
                            && !val_ty.is_assignable_to(&existing_ty)
                        {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "cannot assign `{val_ty}` to `{name}` of type `{existing_ty}`"
                                    ),
                                    *span,
                                )
                                .with_node_id(node_id)
                                .with_expected(existing_ty.to_string())
                                .with_found(val_ty.to_string()),
                            );
                        }
                    }
                }
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                let cond_ty = self.eval_expr(node_id, cond, locals, api_ctx);
                if cond_ty != AionType::Unknown
                    && cond_ty != AionType::Any
                    && cond_ty != AionType::Bool
                {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!("`if` condition in `{node_id}` must be `bool`, found `{cond_ty}`"),
                            cond.span,
                        )
                        .with_node_id(node_id)
                        .with_expected("bool")
                        .with_found(cond_ty.to_string()),
                    );
                }
                let mut then_locals = locals.clone();
                let mut then_muts = mut_locals.clone();
                for s in then_body {
                    self.check_stmt(node_id, s, &mut then_locals, &mut then_muts, api_ctx, in_loop, expected_ret);
                }
                if let Some(eb) = else_body {
                    let mut else_locals = locals.clone();
                    let mut else_muts = mut_locals.clone();
                    for s in eb {
                        self.check_stmt(node_id, s, &mut else_locals, &mut else_muts, api_ctx, in_loop, expected_ret);
                    }
                }
            }
            Stmt::For {
                item,
                index,
                iter,
                body,
                ..
            } => {
                let iter_ty = self.eval_expr(node_id, iter, locals, api_ctx);
                let elem_ty = match iter_ty {
                    AionType::List(inner) => *inner,
                    AionType::Any | AionType::Unknown => AionType::Any,
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_TYPE_MISMATCH",
                                Phase::Checker,
                                format!("`for` loop in `{node_id}` requires `list<T>`, found `{other}`"),
                                iter.span,
                            )
                            .with_node_id(node_id)
                            .with_expected("list<T>")
                            .with_found(other.to_string()),
                        );
                        AionType::Any
                    }
                };
                let mut loop_locals = locals.clone();
                let mut loop_muts = mut_locals.clone();
                loop_locals.insert(item.clone(), elem_ty);
                if let Some(idx_name) = index {
                    loop_locals.insert(idx_name.clone(), AionType::I32);
                }
                for s in body {
                    self.check_stmt(node_id, s, &mut loop_locals, &mut loop_muts, api_ctx, true, expected_ret);
                }
            }
            Stmt::Break { span } | Stmt::Continue { span } => {
                if !in_loop {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_OUTSIDE_LOOP",
                            Phase::Checker,
                            format!("`break`/`continue` in `{node_id}` is only valid inside a `for` loop"),
                            *span,
                        )
                        .with_node_id(node_id),
                    );
                }
            }
            Stmt::Expr {
                expr,
                fallback_err,
                flow,
                ..
            } => {
                if matches!(flow, Some(FlowControl::Ret)) {
                    if api_ctx.is_some() {
                        self.warn_cfg_secret_exposure(node_id, expr, "`-> RET` response");
                    }
                    if let Some(ret_ty) = expected_ret {
                        if !self.check_expr_compatible(node_id, expr, ret_ty, locals) {
                            let actual = self.eval_expr(node_id, expr, locals, api_ctx);
                            if actual != AionType::Unknown && !actual.is_assignable_to(ret_ty) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_TYPE_MISMATCH",
                                        Phase::Checker,
                                        format!(
                                            "`-> RET` in `{node_id}` expects `{ret_ty}`, found `{actual}`"
                                        ),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(ret_ty.to_string())
                                    .with_found(actual.to_string()),
                                );
                            }
                        }
                    } else {
                        let _ = self.eval_expr(node_id, expr, locals, api_ctx);
                    }
                } else {
                    let _ = self.eval_expr(node_id, expr, locals, api_ctx);
                }
                if let Some(err) = fallback_err {
                    let _ = self.eval_expr(node_id, &err.message, locals, api_ctx);
                }
                if let Some(FlowControl::Err(err)) = flow {
                    let _ = self.eval_expr(node_id, &err.message, locals, api_ctx);
                }
            }
        }
    }

    pub(super) fn eval_expr(
        &mut self,
        node_id: &str,
        expr: &Expr,
        locals: &HashMap<String, AionType>,
        api_ctx: Option<&ApiNode>,
    ) -> AionType {
        match &expr.kind {
            ExprKind::Int(n) => {
                if i32::try_from(*n).is_ok() {
                    AionType::I32
                } else {
                    AionType::I64
                }
            }
            ExprKind::Float(_) => AionType::F64,
            ExprKind::Str(_) => AionType::Str,
            ExprKind::Bool(_) => AionType::Bool,
            ExprKind::Null => AionType::Opt(Box::new(AionType::Any)),
            ExprKind::NodeRef(id) => {
                if let Some(ty) = self.signal_or_computed_ty(id) {
                    ty.clone()
                } else if id.prefix() == Some(NodePrefix::Model) && self.models.contains_key(id) {
                    AionType::ModelRef(id.clone())
                } else if id.prefix() == Some(NodePrefix::Enum) && self.enums.contains_key(id) {
                    AionType::Named(format!("__enum__:{id}"))
                } else {
                    AionType::Unknown
                }
            }
            ExprKind::Ident(name) => {
                if name == "CFG" {
                    AionType::Named("__cfg__".to_string())
                } else if name == "theme" {
                    AionType::Named("__theme__".to_string())
                } else if let Some(ty) = locals.get(name) {
                    ty.clone()
                } else if self.ext_nodes.contains_key(name) {
                    AionType::Named(format!("__ext__:{name}"))
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_UNKNOWN_IDENT",
                            Phase::Checker,
                            format!("undefined identifier `{name}` in `{node_id}`"),
                            expr.span,
                        )
                        .with_node_id(node_id)
                        .with_found(name.clone())
                        .with_fix_hint(format!(
                            "Declare `{name}` with `let {name} = ...` or check spelling."
                        )),
                    );
                    AionType::Unknown
                }
            }
            ExprKind::Member { object, field } => {
                let obj_ty = self.eval_expr(node_id, object, locals, api_ctx);
                match obj_ty {
                    AionType::Named(ref tag) if tag.starts_with("__enum__:") => {
                        let enum_id = NodeId::new(&tag["__enum__:".len()..]);
                        if let Some((e, _)) = self.enums.get(&enum_id) {
                            if e.variants.iter().any(|v| v == field) {
                                AionType::EnumRef(enum_id)
                            } else {
                                let variant_refs: Vec<&str> =
                                    e.variants.iter().map(String::as_str).collect();
                                let mut diag = Diagnostic::error(
                                    "E_UNKNOWN_ENUM_VARIANT",
                                    Phase::Checker,
                                    format!("enum `{enum_id}` has no variant `{field}`"),
                                    expr.span,
                                )
                                .with_node_id(node_id)
                                .with_expected(e.variants.join(", "))
                                .with_found(field.clone())
                                .with_fix_hint(format!(
                                    "Use one of: {}.",
                                    e.variants
                                        .iter()
                                        .map(|v| format!("{enum_id}.{v}"))
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                ));
                                if let Some(best) = closest_match(field, &variant_refs, 3) {
                                    if let Some(orig) = self
                                        .program
                                        .nodes
                                        .iter()
                                        .find(|n| n.id.as_str() == node_id)
                                    {
                                        let from = format!("{enum_id}.{field}");
                                        let to = format!("{enum_id}.{best}");
                                        let rendered = aion_ast::format_node(orig);
                                        if rendered.contains(&from) {
                                            diag = diag.with_suggested_patch(serde_json::json!({
                                                "op": "UPSERT",
                                                "code": rendered.replacen(&from, &to, 1)
                                            }));
                                        }
                                    }
                                }
                                self.diagnostics.push(diag);
                                AionType::Unknown
                            }
                        } else {
                            AionType::Unknown
                        }
                    }
                    AionType::Named(ref tag) if tag == "__theme__" => {
                        if self.theme_tokens.contains_key(field) {
                            AionType::Str
                        } else {
                            let mut known: Vec<&str> =
                                self.theme_tokens.keys().map(String::as_str).collect();
                            known.sort();
                            let mut diag = Diagnostic::error(
                                "E_UNKNOWN_THEME_TOKEN",
                                Phase::Checker,
                                format!("unknown theme token `theme.{field}` in `{node_id}`"),
                                expr.span,
                            )
                            .with_node_id(node_id)
                            .with_expected(known.join(", "))
                            .with_found(field.clone())
                            .with_fix_hint(if known.is_empty() {
                                format!("Declare `#THEME{{{field}: #2563EB}}` before using `theme.{field}`.")
                            } else {
                                format!("Use one of: {} or add `{field}` to `#THEME`.", known.join(", "))
                            });
                            if let Some(best) = closest_match(field, &known, 3) {
                                if let Some(orig) = self
                                    .program
                                    .nodes
                                    .iter()
                                    .find(|n| n.id.as_str() == node_id)
                                {
                                    let from = format!("theme.{field}");
                                    let to = format!("theme.{best}");
                                    let rendered = aion_ast::format_node(orig);
                                    if rendered.contains(&from) {
                                        diag = diag.with_suggested_patch(serde_json::json!({
                                            "op": "UPSERT",
                                            "code": rendered.replacen(&from, &to, 1)
                                        }));
                                    }
                                }
                            }
                            self.diagnostics.push(diag);
                            AionType::Unknown
                        }
                    }
                    AionType::Named(ref tag) if tag == "__cfg__" => {
                        if let Some(ty) = self.cfg_vars.get(field) {
                            ty.clone()
                        } else {
                            let known: Vec<&str> =
                                self.cfg_vars.keys().map(String::as_str).collect();
                            let cfg_patch_code = if let Some(cfg_node) = self
                                .program
                                .nodes
                                .iter()
                                .find(|n| matches!(n.kind, NodeKind::Cfg(_)))
                            {
                                let mut fixed_cfg = cfg_node.clone();
                                if let NodeKind::Cfg(ref mut c) = fixed_cfg.kind {
                                    c.vars.push(CfgVar {
                                        name: field.clone(),
                                        ty: AionType::Str,
                                        span: Span::default(),
                                    });
                                }
                                let mut out = String::new();
                                aion_ast::format_flat_node(&fixed_cfg, &mut out);
                                out.trim().to_string()
                            } else {
                                format!("#CFG:ENV{{{field}}}")
                            };
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_UNKNOWN_CFG_VAR",
                                    Phase::Checker,
                                    format!(
                                        "configuration variable `CFG.{field}` is not declared in `#CFG`"
                                    ),
                                    expr.span,
                                )
                                .with_node_id(node_id)
                                .with_expected(known.join(", "))
                                .with_found(field.clone())
                                .with_fix_hint(format!(
                                    "Add `{field}` to `#CFG:ENV{{...}}` or use one of: {}.",
                                    known.join(", ")
                                ))
                                .with_suggested_patch(serde_json::json!({
                                    "op": "UPSERT",
                                    "code": cfg_patch_code
                                })),
                            );
                            AionType::Unknown
                        }
                    }
                    AionType::Named(ref tag) if tag == "__api_in__" => {
                        if let Some(api) = api_ctx {
                            if let Some(f) = api.input_fields.iter().find(|f| &f.name == field) {
                                f.ty.clone()
                            } else {
                                let known: Vec<&str> = api
                                    .input_fields
                                    .iter()
                                    .map(|f| f.name.as_str())
                                    .collect();
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_UNKNOWN_INPUT_FIELD",
                                        Phase::Checker,
                                        format!(
                                            "input field `in.{field}` is not declared in `{node_id}` IN{{...}}"
                                        ),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(known.join(", "))
                                    .with_found(field.clone()),
                                );
                                AionType::Unknown
                            }
                        } else {
                            AionType::Unknown
                        }
                    }
                    AionType::Named(ref tag) if tag == "__api_out__" => {
                        if let Some(api) = api_ctx {
                            if let Some(ApiOutput::Fields(fields)) = &api.output {
                                if let Some(f) = fields.iter().find(|f| &f.name == field) {
                                    f.ty.clone()
                                } else {
                                    let known: Vec<&str> =
                                        fields.iter().map(|f| f.name.as_str()).collect();
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_UNKNOWN_FIELD",
                                            Phase::Checker,
                                            format!(
                                                "API response field `res.{field}` is not declared in OUT{{...}}"
                                            ),
                                            expr.span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(known.join(", "))
                                        .with_found(field.clone())
                                        .with_fix_hint(format!(
                                            "Available fields on `res`: {}.",
                                            known.join(", ")
                                        )),
                                    );
                                    AionType::Unknown
                                }
                            } else {
                                AionType::Unknown
                            }
                        } else {
                            AionType::Unknown
                        }
                    }
                    AionType::ModelRef(ref model_id) => {
                        if let Some((model, _)) = self.models.get(model_id) {
                            if let Some(f) = model.fields.iter().find(|f| &f.name == field) {
                                f.ty.clone()
                            } else {
                                let known: Vec<&str> =
                                    model.fields.iter().map(|f| f.name.as_str()).collect();
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_UNKNOWN_FIELD",
                                        Phase::Checker,
                                        format!(
                                            "model `{}` ({model_id}) has no field `{field}`",
                                            model.name
                                        ),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(known.join(", "))
                                    .with_found(field.clone())
                                    .with_fix_hint(format!(
                                        "Use an existing field on `{}` ({}) or add `{field}: <type>` to `{model_id}`.",
                                        model.name,
                                        known.join(", ")
                                    )),
                                );
                                AionType::Unknown
                            }
                        } else {
                            AionType::Unknown
                        }
                    }
                    AionType::ExtType {
                        ext_alias: Some(ref alias),
                        ref name,
                    } => {
                        if let Some((_, Some(manifest), _)) = self.ext_nodes.get(alias) {
                            if let Some(fields) = manifest.types.get(name) {
                                if let Some(raw_ty) = fields.get(field) {
                                    return AionType::parse(raw_ty).unwrap_or(AionType::Unknown);
                                }
                                let known: Vec<&str> =
                                    fields.keys().map(String::as_str).collect();
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_UNKNOWN_FIELD",
                                        Phase::Ext,
                                        format!(
                                            "external type `@{name}` in `{}` has no field `{field}`",
                                            manifest.id
                                        ),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(known.join(", "))
                                    .with_found(field.clone())
                                    .with_fix_hint(format!(
                                        "Available fields on `@{name}`: {}.",
                                        known.join(", ")
                                    )),
                                );
                            }
                        }
                        AionType::Unknown
                    }
                    AionType::Map(_, val_ty) if matches!(val_ty.as_ref(), AionType::Any) => {
                        AionType::Any
                    }
                    AionType::Any => AionType::Any,
                    AionType::Unknown => AionType::Unknown,
                    _ => AionType::Unknown,
                }
            }
            ExprKind::Call { callee, args } => {
                // Check `<alias>.<method>(...)` or `ctx.<method>(...)`
                if let ExprKind::Member { object, field } = &callee.kind {
                    if let ExprKind::Ident(obj_name) = &object.kind {
                        if obj_name == "ctx"
                            || matches!(locals.get(obj_name), Some(AionType::Named(t)) if t == "__ctx__")
                        {
                            return self.check_ctx_call(node_id, field, args, expr.span, locals, api_ctx);
                        }
                        if self.ext_nodes.contains_key(obj_name) {
                            return self.check_ext_call(
                                node_id, obj_name, field, args, expr.span, locals, api_ctx,
                            );
                        }
                    }
                }
                // Check `#FN_name(args...)` flat backend function call
                if let ExprKind::NodeRef(fn_id) = &callee.kind {
                    if fn_id.prefix() == Some(NodePrefix::Fn) {
                        if let Some((fn_node, _)) = self.fns.get(fn_id).copied() {
                            if args.len() != fn_node.params.len() {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_ARG_COUNT",
                                        Phase::Checker,
                                        format!(
                                            "`{fn_id}` expects {} argument(s), found {}",
                                            fn_node.params.len(),
                                            args.len()
                                        ),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(format!("{} argument(s)", fn_node.params.len()))
                                    .with_found(format!("{} argument(s)", args.len())),
                                );
                            }
                            for (idx, arg) in args.iter().enumerate() {
                                if let Some(param) = fn_node.params.get(idx) {
                                    if self.check_expr_compatible(node_id, arg, &param.ty, locals) {
                                        continue;
                                    }
                                    let actual = self.eval_expr(node_id, arg, locals, api_ctx);
                                    if actual != AionType::Unknown
                                        && !self.is_type_compatible(&actual, &param.ty)
                                    {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!(
                                                    "`{fn_id}` argument `{}` expects `{}`, found `{actual}`",
                                                    param.name, param.ty
                                                ),
                                                arg.span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected(param.ty.to_string())
                                            .with_found(actual.to_string()),
                                        );
                                    }
                                } else {
                                    let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                                }
                            }
                            return fn_node.ret_ty.clone();
                        } else {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_UNKNOWN_NODE",
                                    Phase::Checker,
                                    format!("call to undefined function `{fn_id}` in `{node_id}`"),
                                    expr.span,
                                )
                                .with_node_id(node_id),
                            );
                            return AionType::Unknown;
                        }
                    }
                }
                if let ExprKind::Ident(fname) = &callee.kind {
                    match fname.as_str() {
                        "UID" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Str;
                        }
                        "NOW" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::F64;
                        }
                        "MODULE_LOADED" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            if let Some(first) = args.first() {
                                self.check_std_arg_type(node_id, fname, first, &AionType::Str, locals, api_ctx);
                                if let ExprKind::Str(mod_name) = &first.kind {
                                    if !self.deferred_modules.is_empty()
                                        && !self.deferred_modules.contains_key(mod_name)
                                    {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_UNKNOWN_MODULE",
                                                Phase::Checker,
                                                format!(
                                                    "`MODULE_LOADED(\"{mod_name}\")` in `{node_id}` references undeclared deferred module `{mod_name}`"
                                                ),
                                                first.span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected("declared #USE_DEFERRED module alias")
                                            .with_found(mod_name.clone()),
                                        );
                                    }
                                }
                            }
                            return AionType::Bool;
                        }
                        "TRIM" | "LOWER" | "UPPER" | "REPLACE" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                self.check_std_arg_type(node_id, fname, arg, &AionType::Str, locals, api_ctx);
                            }
                            return AionType::Str;
                        }
                        "JOIN" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            if let Some(first) = args.first() {
                                let _ = self.validate_collection_list_arg(node_id, fname, first, locals, api_ctx);
                            }
                            if let Some(sep) = args.get(1) {
                                self.check_std_arg_type(node_id, fname, sep, &AionType::Str, locals, api_ctx);
                            }
                            for arg in args.iter().skip(2) {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Str;
                        }
                        "FMT_TIME" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            if let Some(secs) = args.first() {
                                self.check_std_arg_type(node_id, fname, secs, &AionType::F64, locals, api_ctx);
                            }
                            for arg in args.iter().skip(1) {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Str;
                        }
                        "FMT_MONEY" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            if let Some(amt) = args.first() {
                                self.check_std_arg_type(node_id, fname, amt, &AionType::F64, locals, api_ctx);
                            }
                            if let Some(sym) = args.get(1) {
                                self.check_std_arg_type(node_id, fname, sym, &AionType::Str, locals, api_ctx);
                            }
                            for arg in args.iter().skip(2) {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Str;
                        }
                        "FMT_DATE" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            if let Some(v) = args.first() {
                                let actual = self.eval_expr(node_id, v, locals, api_ctx);
                                if !matches!(
                                    actual,
                                        AionType::Str
                                        | AionType::I32
                                        | AionType::U32
                                        | AionType::I64
                                        | AionType::U64
                                        | AionType::F64
                                        | AionType::Ts
                                        | AionType::Any
                                        | AionType::Unknown
                                ) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!(
                                                "`FMT_DATE` first argument in `{node_id}` expects `str | i32 | i64 | u64 | f64 | ts`, found `{actual}`"
                                            ),
                                            v.span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected("str | i32 | i64 | u64 | f64 | ts")
                                        .with_found(actual.to_string()),
                                    );
                                }
                            }
                            if let Some(fmt) = args.get(1) {
                                self.check_std_arg_type(node_id, fname, fmt, &AionType::Str, locals, api_ctx);
                            }
                            for arg in args.iter().skip(2) {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Str;
                        }
                        "JSON_STRINGIFY" | "TO_STR" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Str;
                        }
                        "SPLIT" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                self.check_std_arg_type(node_id, fname, arg, &AionType::Str, locals, api_ctx);
                            }
                            return AionType::List(Box::new(AionType::Str));
                        }
                        "CONTAINS" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Bool;
                        }
                        "LIST_PUSH" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            let mut list_ty = AionType::List(Box::new(AionType::Any));
                            if let Some(first) = args.first() {
                                list_ty = self.eval_expr(node_id, first, locals, api_ctx);
                            }
                            for arg in args.iter().skip(1) {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return list_ty;
                        }
                        "FIND" => {
                            if let Some(spec) = aion_ast::spec::std_fn_spec(fname) {
                                if args.len() < spec.min_args || args.len() > spec.max_args {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_ARG_COUNT",
                                            Phase::Checker,
                                            format!(
                                                "`FIND` expects {} argument(s), found {}",
                                                spec.min_args,
                                                args.len()
                                            ),
                                            expr.span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(spec.signature.to_string())
                                        .with_found(format!("{} argument(s)", args.len())),
                                    );
                                }
                            }
                            let elem_ty = args.first().and_then(|first| {
                                self.validate_collection_list_arg(node_id, fname, first, locals, api_ctx)
                            });
                            let field_ty = args.get(1).and_then(|f_arg| {
                                self.validate_collection_field_arg(
                                    node_id,
                                    fname,
                                    elem_ty.as_ref(),
                                    f_arg,
                                    false,
                                    locals,
                                    api_ctx,
                                )
                            });
                            if let Some(arg2) = args.get(2) {
                                self.validate_collection_match_arg(
                                    node_id,
                                    fname,
                                    field_ty.as_ref(),
                                    arg2,
                                    locals,
                                    api_ctx,
                                );
                            }
                            return elem_ty.unwrap_or(AionType::Any);
                        }
                        "AT" => {
                            if let Some(spec) = aion_ast::spec::std_fn_spec(fname) {
                                if args.len() < spec.min_args || args.len() > spec.max_args {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_ARG_COUNT",
                                            Phase::Checker,
                                            format!(
                                                "`AT` expects {} argument(s), found {}",
                                                spec.min_args,
                                                args.len()
                                            ),
                                            expr.span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(spec.signature.to_string())
                                        .with_found(format!("{} argument(s)", args.len())),
                                    );
                                }
                            }
                            let elem_ty = args.first().and_then(|first| {
                                self.validate_collection_list_arg(node_id, fname, first, locals, api_ctx)
                            });
                            if let Some(idx_arg) = args.get(1) {
                                let idx_ty = self.eval_expr(node_id, idx_arg, locals, api_ctx);
                                if !matches!(idx_ty, AionType::I32 | AionType::Any | AionType::Unknown) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!(
                                                "`AT` index in `{node_id}` expects `i32`, found `{idx_ty}`"
                                            ),
                                            idx_arg.span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected("i32")
                                        .with_found(idx_ty.to_string()),
                                    );
                                }
                            }
                            return elem_ty.unwrap_or(AionType::Any);
                        }
                        "FILTER" | "FILTER_CONTAINS" | "SORT_BY" => {
                            if let Some(spec) = aion_ast::spec::std_fn_spec(fname) {
                                if args.len() < spec.min_args || args.len() > spec.max_args {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_ARG_COUNT",
                                            Phase::Checker,
                                            format!(
                                                "`{fname}` expects {}..={} argument(s), found {}",
                                                spec.min_args,
                                                spec.max_args,
                                                args.len()
                                            ),
                                            expr.span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(spec.signature.to_string())
                                        .with_found(format!("{} argument(s)", args.len())),
                                    );
                                }
                            }
                            let elem_ty = args.first().and_then(|first| {
                                self.validate_collection_list_arg(node_id, fname, first, locals, api_ctx)
                            });
                            let field_ty = args.get(1).and_then(|f_arg| {
                                self.validate_collection_field_arg(
                                    node_id,
                                    fname,
                                    elem_ty.as_ref(),
                                    f_arg,
                                    false,
                                    locals,
                                    api_ctx,
                                )
                            });
                            if let Some(arg2) = args.get(2) {
                                match fname.as_str() {
                                    "FILTER" => {
                                        self.validate_collection_match_arg(
                                            node_id,
                                            fname,
                                            field_ty.as_ref(),
                                            arg2,
                                            locals,
                                            api_ctx,
                                        );
                                    }
                                    "FILTER_CONTAINS" => {
                                        let q_ty = self.eval_expr(node_id, arg2, locals, api_ctx);
                                        if !matches!(
                                            q_ty,
                                            AionType::Str | AionType::Any | AionType::Unknown
                                        ) {
                                            self.diagnostics.push(
                                                Diagnostic::error(
                                                    "E_TYPE_MISMATCH",
                                                    Phase::Checker,
                                                    format!(
                                                        "`FILTER_CONTAINS` query in `{node_id}` expects `str`, found `{q_ty}`"
                                                    ),
                                                    arg2.span,
                                                )
                                                .with_node_id(node_id)
                                                .with_expected("str")
                                                .with_found(q_ty.to_string()),
                                            );
                                        }
                                    }
                                    "SORT_BY" => {
                                        let dir_ty = self.eval_expr(node_id, arg2, locals, api_ctx);
                                        if !matches!(
                                            dir_ty,
                                            AionType::Str | AionType::Any | AionType::Unknown
                                        ) {
                                            self.diagnostics.push(
                                                Diagnostic::error(
                                                    "E_TYPE_MISMATCH",
                                                    Phase::Checker,
                                                    format!(
                                                        "`SORT_BY` direction in `{node_id}` expects `str` (`\"asc\"` or `\"desc\"`), found `{dir_ty}`"
                                                    ),
                                                    arg2.span,
                                                )
                                                .with_node_id(node_id)
                                                .with_expected("\"asc\" | \"desc\"")
                                                .with_found(dir_ty.to_string()),
                                            );
                                        } else if let ExprKind::Str(dir_str) = &arg2.kind {
                                            if !dir_str.eq_ignore_ascii_case("asc")
                                                && !dir_str.eq_ignore_ascii_case("desc")
                                            {
                                                self.diagnostics.push(
                                                    Diagnostic::error(
                                                        "E_INVALID_PROP",
                                                        Phase::Checker,
                                                        format!(
                                                            "`SORT_BY` direction in `{node_id}` must be `\"asc\"` or `\"desc\"`, found `\"{dir_str}\"`"
                                                        ),
                                                        arg2.span,
                                                    )
                                                    .with_node_id(node_id)
                                                    .with_expected("asc | desc")
                                                    .with_found(dir_str.clone()),
                                                );
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            for arg in args.iter().skip(3) {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::List(Box::new(elem_ty.unwrap_or(AionType::Any)));
                        }
                        "JSON_PARSE" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            if let Some(raw) = args.first() {
                                self.check_std_arg_type(node_id, fname, raw, &AionType::Str, locals, api_ctx);
                            }
                            if let Some(model_arg) = args.get(1) {
                                match &model_arg.kind {
                                    ExprKind::NodeRef(model_id) => {
                                        if self.models.contains_key(model_id) {
                                            return AionType::ModelRef(model_id.clone());
                                        }
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_UNKNOWN_NODE",
                                                Phase::Checker,
                                                format!(
                                                    "`JSON_PARSE` in `{node_id}` references unknown model `{model_id}`"
                                                ),
                                                model_arg.span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected("declared #M_<Name> model")
                                            .with_found(model_id.as_str())
                                            .with_fix_hint(format!(
                                                "Declare `{model_id}:Name{{...}}` before passing it to `JSON_PARSE(raw, {model_id})`."
                                            )),
                                        );
                                        return AionType::Any;
                                    }
                                    _ => {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!(
                                                    "2nd argument to `JSON_PARSE` in `{node_id}` must be a `#M_<Name>` model reference"
                                                ),
                                                model_arg.span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected("#M_<Name>")
                                            .with_found("expression")
                                            .with_fix_hint("Pass a model ID as 2nd argument, e.g. `JSON_PARSE(raw, #M_User)`."),
                                        );
                                        return AionType::Any;
                                    }
                                }
                            }
                            return AionType::Any;
                        }
                        "SUM" | "AVG" | "SUM_WHERE" => {
                            if let Some(spec) = aion_ast::spec::std_fn_spec(fname) {
                                if args.len() < spec.min_args || args.len() > spec.max_args {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_ARG_COUNT",
                                            Phase::Checker,
                                            format!(
                                                "`{fname}` expects {}..={} argument(s), found {}",
                                                spec.min_args,
                                                spec.max_args,
                                                args.len()
                                            ),
                                            expr.span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(spec.signature.to_string())
                                        .with_found(format!("{} argument(s)", args.len())),
                                    );
                                }
                            }
                            let elem_ty = args.first().and_then(|first| {
                                self.validate_collection_list_arg(node_id, fname, first, locals, api_ctx)
                            });
                            if fname == "SUM" || fname == "AVG" {
                                if let Some(field_arg) = args.get(1) {
                                    let _ = self.validate_collection_field_arg(
                                        node_id,
                                        fname,
                                        elem_ty.as_ref(),
                                        field_arg,
                                        true,
                                        locals,
                                        api_ctx,
                                    );
                                } else if let Some(ref et) = elem_ty {
                                    if !matches!(
                                        et,
                                        AionType::I32
                                            | AionType::F64
                                            | AionType::Any
                                            | AionType::Unknown
                                    ) {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!(
                                                    "`SUM` without a field name in `{node_id}` requires `list<i32|f64>`, found `list<{et}>`"
                                                ),
                                                args[0].span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected("list<i32> | list<f64>")
                                            .with_found(format!("list<{et}>"))
                                            .with_fix_hint(
                                                "Pass a numeric field name as the second argument: `SUM(#S_list, \"amount\")`.",
                                            ),
                                        );
                                    }
                                }
                                for arg in args.iter().skip(2) {
                                    let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                                }
                            } else {
                                // SUM_WHERE(#S_list, sum_field, where_field, match_val)
                                if let Some(sum_field_arg) = args.get(1) {
                                    let _ = self.validate_collection_field_arg(
                                        node_id,
                                        fname,
                                        elem_ty.as_ref(),
                                        sum_field_arg,
                                        true,
                                        locals,
                                        api_ctx,
                                    );
                                }
                                let where_field_ty = args.get(2).and_then(|wf_arg| {
                                    self.validate_collection_field_arg(
                                        node_id,
                                        fname,
                                        elem_ty.as_ref(),
                                        wf_arg,
                                        false,
                                        locals,
                                        api_ctx,
                                    )
                                });
                                if let Some(match_arg) = args.get(3) {
                                    self.validate_collection_match_arg(
                                        node_id,
                                        fname,
                                        where_field_ty.as_ref(),
                                        match_arg,
                                        locals,
                                        api_ctx,
                                    );
                                }
                                for arg in args.iter().skip(4) {
                                    let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                                }
                            }
                            return AionType::F64;
                        }
                        "ROUND"
                        | "MIN"
                        | "MAX"
                        | "CLAMP"
                        | "ABS"
                        | "FLOOR"
                        | "CEIL"
                        | "SQRT"
                        | "POW"
                        | "HYPOT"
                        | "SIN"
                        | "COS"
                        | "TAN"
                        | "ASIN"
                        | "ACOS"
                        | "ATAN"
                        | "ATAN2"
                        | "LN"
                        | "LOG10"
                        | "EXP"
                        | "LERP"
                        | "SIGN"
                        | "RAD"
                        | "DEG"
                        | "PI" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for (idx, arg) in args.iter().enumerate() {
                                let expected = if fname == "ROUND" && idx == 1 {
                                    &AionType::I32
                                } else {
                                    &AionType::F64
                                };
                                self.check_std_arg_type(node_id, fname, arg, expected, locals, api_ctx);
                            }
                            return AionType::F64;
                        }
                        "TO_FLOAT" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::F64;
                        }
                        "COUNT" | "COUNT_WHERE" => {
                            if let Some(spec) = aion_ast::spec::std_fn_spec(fname) {
                                if args.len() < spec.min_args || args.len() > spec.max_args {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_ARG_COUNT",
                                            Phase::Checker,
                                            format!(
                                                "`{fname}` expects {}..={} argument(s), found {}",
                                                spec.min_args,
                                                spec.max_args,
                                                args.len()
                                            ),
                                            expr.span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(spec.signature.to_string())
                                        .with_found(format!("{} argument(s)", args.len())),
                                    );
                                }
                            }
                            let elem_ty = args.first().and_then(|first| {
                                self.validate_collection_list_arg(node_id, fname, first, locals, api_ctx)
                            });
                            if fname == "COUNT_WHERE" {
                                let where_field_ty = args.get(1).and_then(|wf_arg| {
                                    self.validate_collection_field_arg(
                                        node_id,
                                        fname,
                                        elem_ty.as_ref(),
                                        wf_arg,
                                        false,
                                        locals,
                                        api_ctx,
                                    )
                                });
                                if let Some(match_arg) = args.get(2) {
                                    self.validate_collection_match_arg(
                                        node_id,
                                        fname,
                                        where_field_ty.as_ref(),
                                        match_arg,
                                        locals,
                                        api_ctx,
                                    );
                                }
                                for arg in args.iter().skip(3) {
                                    let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                                }
                            } else {
                                for arg in args.iter().skip(1) {
                                    let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                                }
                            }
                            return AionType::I32;
                        }
                        "LEN" | "TO_INT" => {
                            if let Some(spec) = aion_ast::spec::std_fn_spec(fname) {
                                if args.len() < spec.min_args || args.len() > spec.max_args {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_ARG_COUNT",
                                            Phase::Checker,
                                            format!(
                                                "`{fname}` expects {}..={} argument(s), found {}",
                                                spec.min_args,
                                                spec.max_args,
                                                args.len()
                                            ),
                                            expr.span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(spec.signature.to_string())
                                        .with_found(format!("{} argument(s)", args.len())),
                                    );
                                }
                            }
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::I32;
                        }
                        "PICK_FILE" | "PICK_FILES" => {
                            if args.len() > 1 {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_ARG_COUNT",
                                        Phase::Checker,
                                        format!("`{fname}` expects 0..=1 arguments (accept?), found {}", args.len()),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(format!("{fname}(accept?: str)")),
                                );
                            }
                            if let Some(arg) = args.first() {
                                self.check_std_arg_type(node_id, fname, arg, &AionType::Str, locals, api_ctx);
                            }
                            let file_map = AionType::Map(Box::new(AionType::Str), Box::new(AionType::Any));
                            return if fname == "PICK_FILES" {
                                AionType::List(Box::new(file_map))
                            } else {
                                file_map
                            };
                        }
                        "CANVAS_TO_PNG" => {
                            if args.len() != 1 {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_ARG_COUNT",
                                        Phase::Checker,
                                        format!("`CANVAS_TO_PNG` expects 1 argument (#N_canvas), found {}", args.len()),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected("CANVAS_TO_PNG(#N_canvas)"),
                                );
                                return AionType::Bytes;
                            }
                            match &args[0].kind {
                                ExprKind::NodeRef(target_id) => {
                                    match self.uis.get(target_id) {
                                        Some((ui_node, _)) if ui_node.widget == "CANVAS" => {}
                                        Some((ui_node, _)) => {
                                            self.diagnostics.push(
                                                Diagnostic::error(
                                                    "E_INVALID_ARG",
                                                    Phase::Checker,
                                                    format!(
                                                        "`CANVAS_TO_PNG` expects a `CANVAS` node, found `{target_id}` (`{}`)",
                                                        ui_node.widget
                                                    ),
                                                    args[0].span,
                                                )
                                                .with_node_id(node_id)
                                                .with_expected("#N_<canvas_id> (CANVAS)")
                                                .with_found(ui_node.widget.clone()),
                                            );
                                        }
                                        None => {
                                            self.diagnostics.push(
                                                Diagnostic::error(
                                                    "E_UNKNOWN_NODE",
                                                    Phase::Checker,
                                                    format!(
                                                        "`CANVAS_TO_PNG` references undefined UI node `{target_id}`"
                                                    ),
                                                    args[0].span,
                                                )
                                                .with_node_id(node_id),
                                            );
                                        }
                                    }
                                }
                                _ => {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            "`CANVAS_TO_PNG` expects a `#N_*` CANVAS node reference".to_string(),
                                            args[0].span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected("#N_<canvas_id>"),
                                    );
                                }
                            }
                            return AionType::Bytes;
                        }
                        "MAP_GET" => {
                            if args.len() < 2 || args.len() > 3 {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_ARG_COUNT",
                                        Phase::Checker,
                                        format!("`MAP_GET` expects 2..=3 arguments, found {}", args.len()),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected("MAP_GET(map, key, default?)".to_string())
                                    .with_found(format!("{} argument(s)", args.len())),
                                );
                            }
                            let mut default_ty = AionType::Any;
                            for (idx, arg) in args.iter().enumerate() {
                                let ty = self.eval_expr(node_id, arg, locals, api_ctx);
                                if idx == 2 && ty != AionType::Unknown {
                                    default_ty = ty;
                                }
                            }
                            return default_ty;
                        }
                        "REGEX_MATCH" | "REGEX_FIND" | "REGEX_REPLACE" => {
                            let expected_arity = if fname == "REGEX_REPLACE" { 3 } else { 2 };
                            if args.len() != expected_arity {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_ARG_COUNT",
                                        Phase::Checker,
                                        format!(
                                            "`{fname}` expects {expected_arity} arguments, found {}",
                                            args.len()
                                        ),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(format!("{expected_arity} arguments"))
                                    .with_found(format!("{} arguments", args.len())),
                                );
                            }
                            if let Some(pat_arg) = args.get(1) {
                                if let ExprKind::Str(pat) = &pat_arg.kind {
                                    if let Err(err) = regex::Regex::new(pat) {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_INVALID_REGEX",
                                                Phase::Checker,
                                                format!("invalid regex pattern `{pat}` in `{fname}`: {err}"),
                                                pat_arg.span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected("valid regular expression pattern")
                                            .with_found(pat.clone())
                                            .with_fix_hint("Fix the regex syntax (Rust `regex` flavor)"),
                                        );
                                    }
                                }
                            }
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return match fname.as_str() {
                                "REGEX_MATCH" => AionType::Bool,
                                "REGEX_FIND" => AionType::List(Box::new(AionType::Str)),
                                _ => AionType::Str,
                            };
                        }
                        "DATE_PARSE" | "PARSE_DATE" | "DATE_ADD" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Ts;
                        }
                        "DATE_DIFF" | "RAND" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::F64;
                        }
                        "RAND_INT" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                self.check_std_arg_type(node_id, fname, arg, &AionType::I32, locals, api_ctx);
                            }
                            return AionType::I32;
                        }
                        "DATE_PARTS" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Map(Box::new(AionType::Str), Box::new(AionType::I32));
                        }
                        "SLICE" | "REVERSE" | "UNIQUE" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            let elem_ty = args.first().and_then(|first| {
                                self.validate_collection_list_arg(node_id, fname, first, locals, api_ctx)
                            });
                            for arg in args.iter().skip(1) {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::List(Box::new(elem_ty.unwrap_or(AionType::Any)));
                        }
                        "PLUCK" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            let elem_ty = args.first().and_then(|first| {
                                self.validate_collection_list_arg(node_id, fname, first, locals, api_ctx)
                            });
                            let fld_ty = args.get(1).and_then(|fa| {
                                self.validate_collection_field_arg(
                                    node_id,
                                    fname,
                                    elem_ty.as_ref(),
                                    fa,
                                    false,
                                    locals,
                                    api_ctx,
                                )
                            });
                            return AionType::List(Box::new(fld_ty.unwrap_or(AionType::Any)));
                        }
                        "GROUP_BY" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            let elem_ty = args.first().and_then(|first| {
                                self.validate_collection_list_arg(node_id, fname, first, locals, api_ctx)
                            });
                            if let Some(fa) = args.get(1) {
                                let _ = self.validate_collection_field_arg(
                                    node_id,
                                    fname,
                                    elem_ty.as_ref(),
                                    fa,
                                    false,
                                    locals,
                                    api_ctx,
                                );
                            }
                            return AionType::Map(
                                Box::new(AionType::Str),
                                Box::new(AionType::List(Box::new(elem_ty.unwrap_or(AionType::Any)))),
                            );
                        }
                        "KEYS" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::List(Box::new(AionType::Str));
                        }
                        "MERGE" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Map(Box::new(AionType::Str), Box::new(AionType::Any));
                        }
                        "STARTS_WITH" | "ENDS_WITH" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Bool;
                        }
                        "SUBSTR" | "PAD_LEFT" | "PAD_RIGHT" | "URL_ENCODE" | "URL_DECODE"
                        | "CSV_STRINGIFY" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Str;
                        }
                        "BASE64_ENCODE" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            if let Some(arg) = args.first() {
                                let arg_ty = self.eval_expr(node_id, arg, locals, api_ctx);
                                let valid = matches!(
                                    &arg_ty,
                                    AionType::Bytes | AionType::Str | AionType::Any
                                ) || matches!(
                                    &arg_ty,
                                    AionType::List(inner)
                                        if matches!(
                                            inner.as_ref(),
                                            AionType::I32
                                                | AionType::I64
                                                | AionType::U64
                                                | AionType::Any
                                        )
                                );
                                if !valid {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!(
                                                "`BASE64_ENCODE` expects `bytes` or `str`, found `{arg_ty}`"
                                            ),
                                            arg.span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected("bytes | str")
                                        .with_found(format!("{arg_ty}"))
                                        .with_fix_hint(
                                            "Pass `bytes` (e.g. file.bytes or CANVAS_TO_PNG(...)) or `str` to BASE64_ENCODE(...)",
                                        ),
                                    );
                                }
                            }
                            for arg in args.iter().skip(1) {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Str;
                        }
                        "BASE64_DECODE" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            if let Some(arg) = args.first() {
                                let arg_ty = self.eval_expr(node_id, arg, locals, api_ctx);
                                if !matches!(arg_ty, AionType::Str | AionType::Any) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!(
                                                "`BASE64_DECODE` expects `str`, found `{arg_ty}`"
                                            ),
                                            arg.span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected("str")
                                        .with_found(format!("{arg_ty}"))
                                        .with_fix_hint(
                                            "Pass a Base64-encoded `str` to BASE64_DECODE(...)",
                                        ),
                                    );
                                }
                            }
                            for arg in args.iter().skip(1) {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::Bytes;
                        }
                        "CSV_PARSE" => {
                            self.check_std_arity(node_id, fname, args, expr.span);
                            for arg in args {
                                let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                            }
                            return AionType::List(Box::new(AionType::Map(
                                Box::new(AionType::Str),
                                Box::new(AionType::Str),
                            )));
                        }
                        "SLEEP" => {
                            if args.len() != 1 {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_ARG_COUNT",
                                        Phase::Checker,
                                        format!("`SLEEP` expects 1 argument (milliseconds), found {}", args.len()),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected("1 argument (ms: i32)")
                                    .with_found(format!("{} arguments", args.len()))
                                    .with_fix_hint("Call SLEEP(1000) with duration in milliseconds"),
                                );
                            } else {
                                let arg_ty = self.eval_expr(node_id, &args[0], locals, api_ctx);
                                if !matches!(arg_ty, AionType::I32 | AionType::F64 | AionType::Any | AionType::Unknown) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!("`SLEEP` expects numeric milliseconds (`i32`), found `{arg_ty}`"),
                                            args[0].span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected("i32")
                                        .with_found(arg_ty.to_string())
                                        .with_fix_hint("Pass an integer number of milliseconds, e.g. SLEEP(1500)"),
                                    );
                                }
                            }
                            return AionType::Void;
                        }
                        "LOG" => {
                            if args.is_empty() || args.len() > 2 {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_ARG_COUNT",
                                        Phase::Checker,
                                        format!("`LOG` expects 1 or 2 arguments (msg, level?), found {}", args.len()),
                                        expr.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected("1 or 2 arguments (msg: any, level?: str)")
                                    .with_found(format!("{} arguments", args.len()))
                                    .with_fix_hint("Call LOG(\"Procesando...\") or LOG(\"Advertencia\", \"WARN\")"),
                                );
                            } else {
                                let _ = self.eval_expr(node_id, &args[0], locals, api_ctx);
                                if let Some(lvl_arg) = args.get(1) {
                                    let lvl_ty = self.eval_expr(node_id, lvl_arg, locals, api_ctx);
                                    if !matches!(lvl_ty, AionType::Str | AionType::Any | AionType::Unknown) {
                                        self.diagnostics.push(
                                            Diagnostic::error(
                                                "E_TYPE_MISMATCH",
                                                Phase::Checker,
                                                format!("`LOG` level argument expects `str`, found `{lvl_ty}`"),
                                                lvl_arg.span,
                                            )
                                            .with_node_id(node_id)
                                            .with_expected("str")
                                            .with_found(lvl_ty.to_string())
                                            .with_fix_hint("Pass a string log level such as \"INFO\", \"WARN\", \"ERROR\", or \"DEBUG\""),
                                        );
                                    }
                                }
                            }
                            return AionType::Void;
                        }
                        _ => {}
                    }
                }
                let _ = self.eval_expr(node_id, callee, locals, api_ctx);
                for arg in args {
                    let _ = self.eval_expr(node_id, arg, locals, api_ctx);
                }
                AionType::Any
            }
            ExprKind::Object(entries) => {
                for (_, val) in entries {
                    let _ = self.eval_expr(node_id, val, locals, api_ctx);
                }
                AionType::Map(Box::new(AionType::Str), Box::new(AionType::Any))
            }
            ExprKind::List(items) => {
                let mut elem_ty = AionType::Any;
                if let Some(first) = items.first() {
                    elem_ty = self.eval_expr(node_id, first, locals, api_ctx);
                }
                for item in items.iter().skip(1) {
                    let _ = self.eval_expr(node_id, item, locals, api_ctx);
                }
                AionType::List(Box::new(elem_ty))
            }
            ExprKind::Binary { op, left, right } => {
                let lty = self.eval_expr(node_id, left, locals, api_ctx);
                let rty = self.eval_expr(node_id, right, locals, api_ctx);
                match op {
                    BinaryOp::Eq | BinaryOp::Ne => {
                        let enum_mismatch = match (&lty, &rty) {
                            (AionType::EnumRef(a), AionType::EnumRef(b)) if a != b => {
                                Some((a.to_string(), b.to_string()))
                            }
                            (AionType::EnumRef(a), other)
                                if !matches!(
                                    other,
                                    AionType::Any | AionType::Unknown | AionType::EnumRef(_)
                                ) && !matches!(other, AionType::Opt(inner) if matches!(inner.as_ref(), AionType::EnumRef(b) if a == b)) =>
                            {
                                Some((a.to_string(), other.to_string()))
                            }
                            (other, AionType::EnumRef(b))
                                if !matches!(
                                    other,
                                    AionType::Any | AionType::Unknown | AionType::EnumRef(_)
                                ) && !matches!(other, AionType::Opt(inner) if matches!(inner.as_ref(), AionType::EnumRef(a) if a == b)) =>
                            {
                                Some((b.to_string(), other.to_string()))
                            }
                            _ => None,
                        };
                        if let Some((exp, fnd)) = enum_mismatch {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E_TYPE_MISMATCH",
                                    Phase::Checker,
                                    format!(
                                        "cannot compare enum `{exp}` with `{fnd}` using `{:?}`",
                                        op
                                    ),
                                    expr.span,
                                )
                                .with_node_id(node_id)
                                .with_expected(exp.clone())
                                .with_found(fnd)
                                .with_fix_hint(format!(
                                    "Compare with a variant of `{exp}` (e.g. `{exp}.<Variant>`)."
                                )),
                            );
                        }
                        AionType::Bool
                    }
                    BinaryOp::Lt
                    | BinaryOp::Le
                    | BinaryOp::Gt
                    | BinaryOp::Ge
                    | BinaryOp::And
                    | BinaryOp::Or => AionType::Bool,
                    BinaryOp::Coalesce => match lty {
                        AionType::Any | AionType::Unknown => rty,
                        AionType::Opt(inner) => {
                            if matches!(rty, AionType::Any | AionType::Unknown) {
                                (*inner).clone()
                            } else if let AionType::Opt(r_inner) = &rty {
                                if !r_inner.is_assignable_to(&inner)
                                    && !inner.is_assignable_to(r_inner)
                                {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_TYPE_MISMATCH",
                                            Phase::Checker,
                                            format!(
                                                "`??` fallback expects `{}` or `opt<{}>`, found `{rty}`",
                                                inner, inner
                                            ),
                                            right.span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(inner.to_string())
                                        .with_found(rty.to_string()),
                                    );
                                }
                                AionType::Opt(inner)
                            } else if rty.is_assignable_to(&inner) {
                                (*inner).clone()
                            } else {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_TYPE_MISMATCH",
                                        Phase::Checker,
                                        format!(
                                            "`??` fallback expects `{}`, found `{rty}`",
                                            inner
                                        ),
                                        right.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(inner.to_string())
                                    .with_found(rty.to_string()),
                                );
                                (*inner).clone()
                            }
                        }
                        other => {
                            if !matches!(rty, AionType::Any | AionType::Unknown)
                                && !rty.is_assignable_to(&other)
                            {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E_TYPE_MISMATCH",
                                        Phase::Checker,
                                        format!(
                                            "`??` fallback expects `{}`, found `{rty}`",
                                            other
                                        ),
                                        right.span,
                                    )
                                    .with_node_id(node_id)
                                    .with_expected(other.to_string())
                                    .with_found(rty.to_string()),
                                );
                            }
                            other
                        }
                    },
                    BinaryOp::Add if lty == AionType::Str || rty == AionType::Str => AionType::Str,
                    BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod
                        if lty == AionType::F64 || rty == AionType::F64 =>
                    {
                        AionType::F64
                    }
                    BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod
                        if lty == AionType::I64 || rty == AionType::I64 =>
                    {
                        AionType::I64
                    }
                    BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod
                        if lty == AionType::U64 || rty == AionType::U64 =>
                    {
                        AionType::U64
                    }
                    _ => lty,
                }
            }
            ExprKind::Not(inner) => {
                let inner_ty = self.eval_expr(node_id, inner, locals, api_ctx);
                if inner_ty != AionType::Unknown
                    && inner_ty != AionType::Any
                    && inner_ty != AionType::Bool
                {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!("unary `!` requires `bool`, found `{inner_ty}`"),
                            inner.span,
                        )
                        .with_node_id(node_id)
                        .with_expected("bool")
                        .with_found(inner_ty.to_string()),
                    );
                }
                AionType::Bool
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let cond_ty = self.eval_expr(node_id, cond, locals, api_ctx);
                if cond_ty != AionType::Unknown
                    && cond_ty != AionType::Any
                    && cond_ty != AionType::Bool
                {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!("ternary condition requires `bool`, found `{cond_ty}`"),
                            cond.span,
                        )
                        .with_node_id(node_id)
                        .with_expected("bool")
                        .with_found(cond_ty.to_string())
                        .with_fix_hint("Use a boolean expression before `?` (e.g. `#S_ok ? \"OK\" : \"ERR\"`)."),
                    );
                }
                let then_ty = self.eval_expr(node_id, then_expr, locals, api_ctx);
                let else_ty = self.eval_expr(node_id, else_expr, locals, api_ctx);
                let numeric_pair = matches!(
                    (&then_ty, &else_ty),
                    (AionType::I32 | AionType::U32 | AionType::I64 | AionType::U64 | AionType::F64, AionType::I32 | AionType::U32 | AionType::I64 | AionType::U64 | AionType::F64)
                );
                if then_ty != AionType::Unknown
                    && then_ty != AionType::Any
                    && else_ty != AionType::Unknown
                    && else_ty != AionType::Any
                    && then_ty != else_ty
                    && !numeric_pair
                {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_TYPE_MISMATCH",
                            Phase::Checker,
                            format!("ternary branches have incompatible types `{then_ty}` and `{else_ty}`"),
                            else_expr.span,
                        )
                        .with_node_id(node_id)
                        .with_expected(then_ty.to_string())
                        .with_found(else_ty.to_string()),
                    );
                }
                if then_ty == AionType::F64 || else_ty == AionType::F64 {
                    AionType::F64
                } else if then_ty != AionType::Unknown && then_ty != AionType::Any {
                    then_ty
                } else {
                    else_ty
                }
            }
        }
    }

    pub(super) fn check_ctx_call(
        &mut self,
        node_id: &str,
        method: &str,
        args: &[Expr],
        span: Span,
        locals: &HashMap<String, AionType>,
        api_ctx: Option<&ApiNode>,
    ) -> AionType {
        for arg in args {
            let _ = self.eval_expr(node_id, arg, locals, api_ctx);
        }
        match method {
            "hdr" => {
                if args.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.hdr` expects 1 argument (header name), found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.hdr(name: str) -> str"),
                    );
                }
                AionType::Str
            }
            "get" => {
                if args.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.get` expects 1 argument (key), found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.get(key: str) -> any"),
                    );
                }
                AionType::Any
            }
            "set" => {
                if args.len() != 2 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.set` expects 2 arguments (key, value), found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.set(key: str, value: any) -> void"),
                    );
                }
                AionType::Void
            }
            "param" => {
                if args.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.param` expects 1 argument (route param name), found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.param(name: str) -> str"),
                    );
                }
                AionType::Str
            }
            "query" => {
                if args.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.query` expects 1 argument (query param name), found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.query(name: str) -> str"),
                    );
                }
                AionType::Str
            }
            "raw_body" => {
                if !args.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.raw_body` expects 0 arguments, found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.raw_body() -> bytes"),
                    );
                }
                AionType::Bytes
            }
            "raw_body_str" => {
                if !args.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.raw_body_str` expects 0 arguments, found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.raw_body_str() -> str"),
                    );
                }
                AionType::Str
            }
            "form_field" => {
                if args.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.form_field` expects 1 argument (field name), found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.form_field(name: str) -> str"),
                    );
                }
                AionType::Str
            }
            "file_bytes" => {
                if args.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.file_bytes` expects 1 argument (field name), found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.file_bytes(name: str) -> bytes"),
                    );
                }
                AionType::Bytes
            }
            "file_name" => {
                if args.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.file_name` expects 1 argument (field name), found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.file_name(name: str) -> str"),
                    );
                }
                AionType::Str
            }
            "file_content_type" => {
                if args.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.file_content_type` expects 1 argument (field name), found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.file_content_type(name: str) -> str"),
                    );
                }
                AionType::Str
            }
            "has_file" => {
                if args.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.has_file` expects 1 argument (field name), found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.has_file(name: str) -> bool"),
                    );
                }
                AionType::Bool
            }
            "is_cancelled" => {
                if !args.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.is_cancelled` expects 0 arguments, found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.is_cancelled() -> bool"),
                    );
                }
                AionType::Bool
            }
            "tick" => {
                if !args.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.tick` expects 0 arguments, found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.tick() -> i64"),
                    );
                }
                AionType::I64
            }
            "dt_s" => {
                if !args.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.dt_s` expects 0 arguments, found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.dt_s() -> f64"),
                    );
                }
                AionType::F64
            }
            "overruns" => {
                if !args.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_ARG_COUNT",
                            Phase::Checker,
                            format!("`ctx.overruns` expects 0 arguments, found {}", args.len()),
                            span,
                        )
                        .with_node_id(node_id)
                        .with_expected("ctx.overruns() -> i32"),
                    );
                }
                AionType::I32
            }
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E_UNKNOWN_METHOD",
                        Phase::Checker,
                        format!("context `ctx` has no method `{other}`"),
                        span,
                    )
                    .with_node_id(node_id)
                    .with_expected("hdr, get, set, param, query, raw_body, raw_body_str, form_field, file_bytes, file_name, file_content_type, has_file, is_cancelled, tick, dt_s, overruns")
                    .with_found(other.to_string())
                    .with_fix_hint("Use one of `ctx.hdr(name)`, `ctx.get(key)`, `ctx.set(key, value)`, `ctx.param(name)`, `ctx.query(name)`, `ctx.form_field(name)`, `ctx.file_bytes(name)`, `ctx.file_name(name)`, `ctx.file_content_type(name)`, `ctx.has_file(name)`, `ctx.is_cancelled()`, `ctx.tick()`, `ctx.dt_s()`, or `ctx.overruns()`."),
                );
                AionType::Unknown
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_ext_call(
        &mut self,
        node_id: &str,
        alias: &str,
        method: &str,
        args: &[Expr],
        span: Span,
        locals: &HashMap<String, AionType>,
        api_ctx: Option<&ApiNode>,
    ) -> AionType {
        let arg_types: Vec<AionType> = args
            .iter()
            .map(|a| self.eval_expr(node_id, a, locals, api_ctx))
            .collect();

        let Some((ext_node, manifest_opt, _)) = self.ext_nodes.get(alias).copied() else {
            return AionType::Unknown;
        };

        let Some(manifest) = manifest_opt else {
            // Already reported E_EXT_NOT_FOUND in collect_symbols.
            return AionType::Unknown;
        };

        if ext_node.module_id == "aion/sqlite"
            && matches!(method, "exec" | "query" | "query_one" | "query_page")
        {
            if let Some(sql_arg) = args.first() {
                match &sql_arg.kind {
                    ExprKind::Str(sql) => {
                        let expected_params = count_sql_placeholders(sql);
                        if let Some(params_arg) = args.get(1) {
                            if let ExprKind::List(items) = &params_arg.kind {
                                if items.len() != expected_params {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E_SQL_PARAM_MISMATCH",
                                            Phase::Checker,
                                            format!(
                                                "SQL query in `{alias}.{method}` at `{node_id}` has {expected_params} `?` placeholder(s), but `params` list provides {}",
                                                items.len()
                                            ),
                                            params_arg.span,
                                        )
                                        .with_node_id(node_id)
                                        .with_expected(format!("{expected_params} param(s)"))
                                        .with_found(format!("{} param(s)", items.len()))
                                        .with_fix_hint(format!(
                                            "Ensure the `params` list in `{alias}.{method}` has exactly {expected_params} value(s) matching the `?` placeholders."
                                        )),
                                    );
                                }
                            }
                        }
                    }
                    _ => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E_DYNAMIC_SQL",
                                Phase::Checker,
                                format!(
                                    "dynamic SQL expression in `{alias}.{method}` at `{node_id}` is forbidden to prevent SQL injection"
                                ),
                                sql_arg.span,
                            )
                            .with_node_id(node_id)
                            .with_expected("static SQL string literal with `?` placeholders")
                            .with_found("non-literal SQL expression")
                            .with_fix_hint(format!(
                                "Pass a static SQL string literal as the first argument to `{alias}.{method}(\"SELECT ... WHERE id = ?\", [val])` and bind dynamic values via the `params` list."
                            )),
                        );
                    }
                }
            }
        }

        let Some(sig) = manifest.fns.get(method) else {
            let available: BTreeMap<&str, String> = manifest
                .fns
                .iter()
                .map(|(name, s)| (name.as_str(), s.format_signature(name)))
                .collect();
            let sig_list: Vec<String> = available.values().cloned().collect();
            let names_list: Vec<&str> = available.keys().copied().collect();

            self.diagnostics.push(
                Diagnostic::error(
                    "E_EXT_METHOD_NOT_FOUND",
                    Phase::Ext,
                    format!(
                        "method `{method}` does not exist on external module `{}@{}` (alias `{alias}`)",
                        ext_node.module_id, manifest.ver
                    ),
                    span,
                )
                .with_node_id(node_id)
                .with_expected(sig_list.join("; "))
                .with_found(format!("{alias}.{method}"))
                .with_fix_hint(format!(
                    "Replace `{alias}.{method}` with a valid method from `{}`: {}.",
                    manifest.id,
                    names_list.join(", ")
                )),
            );
            return AionType::Unknown;
        };

        let is_client = self.is_client_context(node_id, api_ctx);
        if is_client && !sig.allows_client() {
            self.diagnostics.push(
                Diagnostic::error(
                    "E_EXT_SERVER_ONLY",
                    Phase::Ext,
                    format!(
                        "`{alias}.{method}` (`{}@{}`) is server-only and cannot be called from client node `{node_id}`",
                        ext_node.module_id, manifest.ver
                    ),
                    span,
                )
                .with_node_id(node_id)
                .with_expected("server context (#API, #MW, #FN, #JOB, #TASK)")
                .with_found(format!("client node `{node_id}`"))
                .with_fix_hint(format!(
                    "Move `{alias}.{method}(...)` into an `#API` or `#MW` node and call it from UI via `CALL(#API_..., ...)`."
                )),
            );
        } else if !is_client && !sig.allows_server() {
            self.diagnostics.push(
                Diagnostic::error(
                    "E_EXT_CLIENT_ONLY",
                    Phase::Ext,
                    format!(
                        "`{alias}.{method}` (`{}@{}`) is client-only and cannot be called from server node `{node_id}`",
                        ext_node.module_id, manifest.ver
                    ),
                    span,
                )
                .with_node_id(node_id)
                .with_expected("client context (#N, #ACT)")
                .with_found(format!("server node `{node_id}`"))
                .with_fix_hint(format!(
                    "Invoke `{alias}.{method}(...)` inside a UI event handler or `#ACT` action instead of `{node_id}`."
                )),
            );
        }

        let min_args = sig.args.iter().filter(|a| !a.opt).count();
        let max_args = sig.args.len();
        if args.len() < min_args || args.len() > max_args {
            self.diagnostics.push(
                Diagnostic::error(
                    "E_EXT_ARG_COUNT",
                    Phase::Ext,
                    format!(
                        "`{alias}.{method}` expects {min_args}..={max_args} argument(s), found {}",
                        args.len()
                    ),
                    span,
                )
                .with_node_id(node_id)
                .with_expected(sig.format_signature(method))
                .with_found(format!("{} argument(s)", args.len()))
                .with_fix_hint(format!(
                    "Update call to match `{}`.",
                    sig.format_signature(method)
                )),
            );
            return AionType::Unknown;
        }

        for (idx, (arg_expr, actual_ty)) in args.iter().zip(arg_types.iter()).enumerate() {
            let expected_spec = &sig.args[idx];
            if let Ok(mut expected_ty) = AionType::parse(&expected_spec.t) {
                attach_ext_alias(&mut expected_ty, alias);
                if *actual_ty != AionType::Unknown && !actual_ty.is_assignable_to(&expected_ty) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E_EXT_ARG_TYPE",
                            Phase::Ext,
                            format!(
                                "argument `{}` (#{}) of `{alias}.{method}` expects `{}`, found `{}`",
                                expected_spec.n,
                                idx + 1,
                                expected_spec.t,
                                actual_ty
                            ),
                            arg_expr.span,
                        )
                        .with_node_id(node_id)
                        .with_expected(sig.format_signature(method))
                        .with_found(format!("{}: {}", expected_spec.n, actual_ty))
                        .with_fix_hint(format!(
                            "Pass a `{}` value for `{}` in `{alias}.{method}`.",
                            expected_spec.t, expected_spec.n
                        )),
                    );
                }
            }
        }

        let mut ret_ty = AionType::parse(&sig.ret).unwrap_or(AionType::Unknown);
        attach_ext_alias(&mut ret_ty, alias);
        ret_ty
    }

    /// Validates explicit `SELECT col1, col2 FROM ...` projections in `aion/sqlite` `query`/`query_one`
    /// calls against the target `#M_*` model fields when assigned to a typed signal/variable/output.
    pub(super) fn check_sql_query_against_model(
        &mut self,
        node_id: &str,
        expr: &Expr,
        expected_ty: &AionType,
    ) {
        let model_id = match expected_ty {
            AionType::ModelRef(m) => m,
            AionType::List(inner) | AionType::Opt(inner) => match inner.as_ref() {
                AionType::ModelRef(m) => m,
                AionType::Opt(inner2) => match inner2.as_ref() {
                    AionType::ModelRef(m) => m,
                    _ => return,
                },
                _ => return,
            },
            _ => return,
        };
        let Some((model, _)) = self.models.get(model_id).copied() else {
            return;
        };

        let ExprKind::Call { callee, args } = &expr.kind else {
            return;
        };
        let ExprKind::Member { object, field: method } = &callee.kind else {
            return;
        };
        if !matches!(method.as_str(), "query" | "query_one") {
            return;
        }
        let ExprKind::Ident(alias) = &object.kind else {
            return;
        };
        let Some((ext_node, _, _)) = self.ext_nodes.get(alias.as_str()).copied() else {
            return;
        };
        if ext_node.module_id != "aion/sqlite" {
            return;
        }
        let Some(Expr {
            kind: ExprKind::Str(sql),
            span,
        }) = args.first()
        else {
            return;
        };

        let Some(cols) = extract_sql_select_columns(sql) else {
            return;
        };
        let known: Vec<&str> = model.fields.iter().map(|f| f.name.as_str()).collect();
        for col in cols {
            if !known.contains(&col.as_str()) {
                let suggestion = closest_match(&col, &known, 2);
                let hint = match suggestion {
                    Some(best) => format!(
                        "Did you mean `{best}`? Fields declared on `{}` ({model_id}): {}.",
                        model.name,
                        known.join(", ")
                    ),
                    None => format!(
                        "Fields declared on `{}` ({model_id}): {}.",
                        model.name,
                        known.join(", ")
                    ),
                };
                let mut diag = Diagnostic::error(
                    "E_SQL_COLUMN_MISMATCH",
                    Phase::Checker,
                    format!(
                        "SQL query in `{node_id}` projects column `{col}`, which does not exist on target model `{}` ({model_id})",
                        model.name
                    ),
                    *span,
                )
                .with_node_id(node_id)
                .with_expected(known.join(", "))
                .with_found(col.clone())
                .with_fix_hint(hint);

                if let Some(best) = suggestion {
                    if let Some(orig_node) = self.program.get(&NodeId::new(node_id)) {
                        let rendered = aion_ast::format_node(orig_node);
                        let replaced = replace_sql_word(&rendered, &col, best);
                        if replaced != rendered {
                            diag = diag.with_suggested_patch(serde_json::json!({
                                "op": "UPSERT",
                                "code": replaced
                            }));
                        }
                    }
                }
                self.diagnostics.push(diag);
            }
        }
    }
}

/// Counts `?` bind placeholders in a SQL literal, ignoring single/double-quoted string literals.
fn count_sql_placeholders(sql: &str) -> usize {
    let mut count = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = sql.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' if !in_double => {
                if in_single && chars.peek() == Some(&'\'') {
                    chars.next();
                } else {
                    in_single = !in_single;
                }
            }
            '"' if !in_single => {
                in_double = !in_double;
            }
            '?' if !in_single && !in_double => {
                count += 1;
            }
            _ => {}
        }
    }
    count
}

/// Extracts explicit projected column names from a simple `SELECT <cols> FROM ...` statement.
/// Returns `None` for `SELECT *`, non-SELECT statements, or complex subqueries.
fn extract_sql_select_columns(sql: &str) -> Option<Vec<String>> {
    let trimmed = sql.trim();
    let upper = trimmed.to_ascii_uppercase();
    if !upper.starts_with("SELECT ") && !upper.starts_with("SELECT\t") && !upper.starts_with("SELECT\n") {
        return None;
    }
    let after_select = &trimmed[6..];
    let after_upper = after_select.to_ascii_uppercase();
    // Find top-level ` FROM ` (depth 0 outside parentheses).
    let mut depth = 0usize;
    let bytes = after_upper.as_bytes();
    let mut from_pos = None;
    for i in 0..bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            _ if depth == 0 && after_upper[i..].starts_with("FROM") => {
                let prev_ok = i == 0 || bytes[i - 1].is_ascii_whitespace();
                let next_ok = i + 4 >= bytes.len() || bytes[i + 4].is_ascii_whitespace();
                if prev_ok && next_ok {
                    from_pos = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let cols_slice = after_select[..from_pos?].trim();
    let cols_slice = cols_slice
        .strip_prefix("DISTINCT ")
        .or_else(|| cols_slice.strip_prefix("distinct "))
        .unwrap_or(cols_slice);

    let mut cols = Vec::new();
    let mut current = String::new();
    let mut paren = 0usize;
    for ch in cols_slice.chars() {
        match ch {
            '(' => {
                paren += 1;
                current.push(ch);
            }
            ')' => {
                paren = paren.saturating_sub(1);
                current.push(ch);
            }
            ',' if paren == 0 => {
                if let Some(name) = parse_sql_projection_name(&current) {
                    cols.push(name);
                }
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    if !current.trim().is_empty() {
        if let Some(name) = parse_sql_projection_name(&current) {
            cols.push(name);
        }
    }
    if cols.is_empty() {
        None
    } else {
        Some(cols)
    }
}

fn parse_sql_projection_name(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() || t == "*" || t.ends_with(".*") {
        return None;
    }
    // Check explicit `AS alias` (case-insensitive)
    let tokens: Vec<&str> = t.split_whitespace().collect();
    if tokens.len() >= 3 && tokens[tokens.len() - 2].eq_ignore_ascii_case("AS") {
        let alias = tokens.last()?.trim_matches(|c| c == '"' || c == '`' || c == '[' || c == ']');
        if is_simple_ident(alias) {
            return Some(alias.to_string());
        }
        return None;
    }
    // Skip complex expressions without explicit `AS alias`
    if t.contains('(') || t.contains(' ') {
        return None;
    }
    let col = t
        .rsplit('.')
        .next()
        .unwrap_or(t)
        .trim_matches(|c| c == '"' || c == '`' || c == '[' || c == ']');
    if is_simple_ident(col) {
        Some(col.to_string())
    } else {
        None
    }
}

fn is_simple_ident(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn replace_sql_word(haystack: &str, from: &str, to: &str) -> String {
    let mut out = String::with_capacity(haystack.len());
    let mut rest = haystack;
    let mut replaced_once = false;
    while !replaced_once {
        let Some(pos) = rest.find(from) else {
            break;
        };
        let before_ok = pos == 0
            || !rest[..pos]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        let after_idx = pos + from.len();
        let after_ok = after_idx >= rest.len()
            || !rest[after_idx..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        if before_ok && after_ok {
            out.push_str(&rest[..pos]);
            out.push_str(to);
            rest = &rest[after_idx..];
            replaced_once = true;
        } else {
            out.push_str(&rest[..after_idx]);
            rest = &rest[after_idx..];
        }
    }
    out.push_str(rest);
    out
}
