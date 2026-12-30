use std::ops::Range;

use aion_ast::{
    ActionNode, AionType, ApiNode, ApiOutput, BinaryOp, CfgNode, CfgVar, ComponentNode,
    ComponentParam, ComputedNode, EnumNode, ErrAction, EventAction, EventHandler, Expr, ExprKind,
    ExtNode, FieldConstraint, FieldDef, FlatNode, FlowControl, FnNode, HttpMethod, JobNode,
    ModelNode, MwNode, NodeId, NodeKind, NodePrefix, Program, PropValue, SignalAssign, SignalNode,
    Span, SrvNode, SrvProp, Stmt, TaskNode, TestNode, TestStmt, ThemeNode, ThemeToken, UiArg,
    UiBody, UiNode, UseNode,
};
use chumsky::prelude::*;

use crate::lexer::Token;

fn to_span(src: &str, r: Range<usize>) -> Span {
    Span::from_range(src, r.start, r.end)
}

fn ident_parser() -> impl Parser<Token, String, Error = Simple<Token>> + Clone {
    select! { Token::Ident(s) => s }.labelled("identifier")
}

fn node_tag_parser() -> impl Parser<Token, String, Error = Simple<Token>> + Clone {
    select! { Token::NodeTag(s) => s }.labelled("node tag (#...)")
}

fn string_parser() -> impl Parser<Token, String, Error = Simple<Token>> + Clone {
    select! { Token::Str(s) => s }.labelled("string literal")
}

fn type_parser() -> impl Parser<Token, AionType, Error = Simple<Token>> + Clone {
    recursive(|ty| {
        let list_ty = select! { Token::Ident(s) if s == "list" => () }
            .ignore_then(just(Token::Lt))
            .ignore_then(ty.clone())
            .then_ignore(just(Token::Gt))
            .map(|inner| AionType::List(Box::new(inner)));

        let opt_ty = select! { Token::Ident(s) if s == "opt" => () }
            .ignore_then(just(Token::Lt))
            .ignore_then(ty.clone())
            .then_ignore(just(Token::Gt))
            .map(|inner| AionType::Opt(Box::new(inner)));

        let map_ty = select! { Token::Ident(s) if s == "map" => () }
            .ignore_then(just(Token::Lt))
            .ignore_then(ty.clone())
            .then_ignore(just(Token::Comma))
            .then(ty)
            .then_ignore(just(Token::Gt))
            .map(|(k, v)| AionType::Map(Box::new(k), Box::new(v)));

        let ext_ty = select! { Token::AtIdent(name) => AionType::ExtType { ext_alias: None, name } };

        let model_or_enum_ref = node_tag_parser().map(|id| {
            let nid = NodeId::new(id);
            if nid.prefix() == Some(NodePrefix::Enum) {
                AionType::EnumRef(nid)
            } else {
                AionType::ModelRef(nid)
            }
        });

        let prim_or_named = select! { Token::Ident(s) if s != "list" && s != "map" && s != "opt" => s }.map(|s| match s.as_str() {
            "i32" => AionType::I32,
            "u32" => AionType::U32,
            "i64" => AionType::I64,
            "u64" => AionType::U64,
            "f64" => AionType::F64,
            "str" => AionType::Str,
            "bool" => AionType::Bool,
            "bytes" => AionType::Bytes,
            "ts" => AionType::Ts,
            "void" => AionType::Void,
            "any" => AionType::Any,
            _ => AionType::Named(s),
        });

        choice((list_ty, opt_ty, map_ty, ext_ty, model_or_enum_ref, prim_or_named)).labelled("type")
    })
}

/// Parses `<type> =`, including `list<T>=` and `map<K,V>=` where `>=` was lexed as `Token::Ge`.
fn type_then_eq_parser() -> impl Parser<Token, AionType, Error = Simple<Token>> + Clone {
    let fused_list = select! { Token::Ident(s) if s == "list" => () }
        .ignore_then(just(Token::Lt))
        .ignore_then(type_parser())
        .then_ignore(just(Token::Ge))
        .map(|inner| AionType::List(Box::new(inner)));

    let fused_opt = select! { Token::Ident(s) if s == "opt" => () }
        .ignore_then(just(Token::Lt))
        .ignore_then(type_parser())
        .then_ignore(just(Token::Ge))
        .map(|inner| AionType::Opt(Box::new(inner)));

    let fused_map = select! { Token::Ident(s) if s == "map" => () }
        .ignore_then(just(Token::Lt))
        .ignore_then(type_parser())
        .then_ignore(just(Token::Comma))
        .then(type_parser())
        .then_ignore(just(Token::Ge))
        .map(|(k, v)| AionType::Map(Box::new(k), Box::new(v)));

    choice((
        fused_list,
        fused_opt,
        fused_map,
        type_parser().then_ignore(just(Token::Eq)),
    ))
}

fn field_def_parser<'a>(
    src: &'a str,
) -> impl Parser<Token, FieldDef, Error = Simple<Token>> + Clone + 'a {
    let constraint = ident_parser()
        .then_ignore(just(Token::Colon))
        .then(expr_parser(src))
        .map_with_span(move |(key, value), range| FieldConstraint {
            key,
            value,
            span: to_span(src, range),
        });

    let constraints = constraint
        .separated_by(just(Token::Comma))
        .allow_trailing()
        .delimited_by(just(Token::LBracket), just(Token::RBracket))
        .or_not()
        .map(|c| c.unwrap_or_default());

    let at_tag = select! { Token::AtIdent(name) if name == "tag" => () }
        .ignore_then(
            select! { Token::Int(n) => n }
                .delimited_by(just(Token::LParen), just(Token::RParen)),
        )
        .map_with_span(move |n, range| {
            let sp = to_span(src, range);
            FieldConstraint {
                key: "tag".to_string(),
                value: Expr {
                    kind: ExprKind::Int(n),
                    span: sp,
                },
                span: sp,
            }
        })
        .or_not();

    ident_parser()
        .then_ignore(just(Token::Colon))
        .then(type_parser())
        .then(constraints)
        .then(at_tag)
        .map_with_span(move |(((name, ty), mut constraints), tag_opt), range| {
            if let Some(tag_c) = tag_opt {
                constraints.push(tag_c);
            }
            FieldDef {
                name,
                ty,
                constraints,
                span: to_span(src, range),
            }
        })
        .labelled("field definition")
}

fn expr_parser<'a>(src: &'a str) -> impl Parser<Token, Expr, Error = Simple<Token>> + Clone + 'a {
    recursive(move |expr| {
        let obj_key = choice((
            ident_parser(),
            select! { Token::DollarIdent(s) => s },
            string_parser(),
        ));

        let object_lit = obj_key
            .then_ignore(just(Token::Colon))
            .then(expr.clone())
            .separated_by(just(Token::Comma))
            .allow_trailing()
            .delimited_by(just(Token::LBrace), just(Token::RBrace))
            .map(ExprKind::Object);

        let list_lit = expr
            .clone()
            .separated_by(just(Token::Comma))
            .allow_trailing()
            .delimited_by(just(Token::LBracket), just(Token::RBracket))
            .map(ExprKind::List);

        let neg_num = just(Token::Minus).ignore_then(choice((
            select! { Token::Int(n) => ExprKind::Int(-n) },
            select! { Token::Float(s) => s }.try_map(|s, span| {
                s.parse::<f64>()
                    .map(|v| ExprKind::Float(-v))
                    .map_err(|e| Simple::custom(span, format!("invalid float `{s}`: {e}")))
            }),
        )));

        let atom = choice((
            neg_num,
            select! { Token::Int(n) => ExprKind::Int(n) },
            select! { Token::Float(s) => s }.try_map(|s, span| {
                s.parse::<f64>()
                    .map(ExprKind::Float)
                    .map_err(|e| Simple::custom(span, format!("invalid float `{s}`: {e}")))
            }),
            string_parser().map(ExprKind::Str),
            select! { Token::Bool(b) => ExprKind::Bool(b) },
            just(Token::Null).to(ExprKind::Null),
            node_tag_parser().map(|tag| ExprKind::NodeRef(NodeId::new(tag))),
            ident_parser().map(ExprKind::Ident),
            object_lit,
            list_lit,
            expr.clone()
                .delimited_by(just(Token::LParen), just(Token::RParen))
                .map(|e| e.kind),
        ))
        .map_with_span(move |kind, range| Expr {
            kind,
            span: to_span(src, range),
        });

        enum Postfix {
            Member(String),
            Call(Vec<Expr>),
        }

        let member_op = just(Token::Dot)
            .ignore_then(ident_parser())
            .map(Postfix::Member);

        let call_op = expr
            .clone()
            .separated_by(just(Token::Comma))
            .allow_trailing()
            .delimited_by(just(Token::LParen), just(Token::RParen))
            .map(Postfix::Call);

        let postfix = atom
            .then(
                member_op
                    .or(call_op)
                    .map_with_span(move |op, range| (op, range))
                    .repeated(),
            )
            .foldl(move |lhs, (op, op_range)| {
                let span = Span::from_range(src, lhs.span.start, op_range.end);
                let kind = match op {
                    Postfix::Member(field) => ExprKind::Member {
                        object: Box::new(lhs),
                        field,
                    },
                    Postfix::Call(args) => ExprKind::Call {
                        callee: Box::new(lhs),
                        args,
                    },
                };
                Expr { kind, span }
            });

        let unary = just(Token::Bang)
            .repeated()
            .then(postfix)
            .map_with_span(move |(bangs, mut inner), range| {
                for _ in bangs {
                    inner = Expr {
                        kind: ExprKind::Not(Box::new(inner)),
                        span: to_span(src, range.clone()),
                    };
                }
                inner
            });

        let product = unary
            .clone()
            .then(
                choice((
                    just(Token::Star).to(BinaryOp::Mul),
                    just(Token::Slash).to(BinaryOp::Div),
                    just(Token::Percent).to(BinaryOp::Mod),
                ))
                .then(unary)
                .repeated(),
            )
            .foldl(move |left, (op, right)| {
                let span = Span::from_range(src, left.span.start, right.span.end);
                Expr {
                    kind: ExprKind::Binary {
                        op,
                        left: Box::new(left),
                        right: Box::new(right),
                    },
                    span,
                }
            });

        let sum = product
            .clone()
            .then(
                choice((
                    just(Token::Plus).to(BinaryOp::Add),
                    just(Token::Minus).to(BinaryOp::Sub),
                ))
                .then(product)
                .repeated(),
            )
            .foldl(move |left, (op, right)| {
                let span = Span::from_range(src, left.span.start, right.span.end);
                Expr {
                    kind: ExprKind::Binary {
                        op,
                        left: Box::new(left),
                        right: Box::new(right),
                    },
                    span,
                }
            });

        let cmp = sum
            .clone()
            .then(
                choice((
                    just(Token::EqEq).to(BinaryOp::Eq),
                    just(Token::NotEq).to(BinaryOp::Ne),
                    just(Token::Lt).to(BinaryOp::Lt),
                    just(Token::Le).to(BinaryOp::Le),
                    just(Token::Gt).to(BinaryOp::Gt),
                    just(Token::Ge).to(BinaryOp::Ge),
                ))
                .then(sum)
                .repeated(),
            )
            .foldl(move |left, (op, right)| {
                let span = Span::from_range(src, left.span.start, right.span.end);
                Expr {
                    kind: ExprKind::Binary {
                        op,
                        left: Box::new(left),
                        right: Box::new(right),
                    },
                    span,
                }
            });

        let logical = cmp
            .clone()
            .then(
                choice((
                    just(Token::AndAnd).to(BinaryOp::And),
                    just(Token::OrOr).to(BinaryOp::Or),
                ))
                .then(cmp)
                .repeated(),
            )
            .foldl(move |left, (op, right)| {
                let span = Span::from_range(src, left.span.start, right.span.end);
                Expr {
                    kind: ExprKind::Binary {
                        op,
                        left: Box::new(left),
                        right: Box::new(right),
                    },
                    span,
                }
            });

        let coalesce = logical
            .clone()
            .then(
                just(Token::QuestionQuestion)
                    .to(BinaryOp::Coalesce)
                    .then(logical)
                    .repeated(),
            )
            .foldl(move |left, (op, right)| {
                let span = Span::from_range(src, left.span.start, right.span.end);
                Expr {
                    kind: ExprKind::Binary {
                        op,
                        left: Box::new(left),
                        right: Box::new(right),
                    },
                    span,
                }
            });

        coalesce
            .then(
                just(Token::Question)
                    .ignore_then(expr.clone())
                    .then_ignore(just(Token::Colon))
                    .then(expr.clone())
                    .or_not(),
            )
            .map(move |(cond, branches)| match branches {
                Some((then_expr, else_expr)) => {
                    let span = Span::from_range(src, cond.span.start, else_expr.span.end);
                    Expr {
                        kind: ExprKind::Ternary {
                            cond: Box::new(cond),
                            then_expr: Box::new(then_expr),
                            else_expr: Box::new(else_expr),
                        },
                        span,
                    }
                }
                None => cond,
            })
            .labelled("expression")
    })
}

fn err_action_parser<'a>(
    src: &'a str,
) -> impl Parser<Token, ErrAction, Error = Simple<Token>> + Clone + 'a {
    select! { Token::Ident(s) if s == "ERR" => () }
        .ignore_then(just(Token::LParen))
        .ignore_then(select! { Token::Int(n) => n as i32 })
        .then_ignore(just(Token::Comma))
        .then(expr_parser(src))
        .then_ignore(just(Token::RParen))
        .map_with_span(move |(status, message), range| ErrAction {
            status,
            message,
            span: to_span(src, range),
        })
        .labelled("ERR(status, message)")
}

fn stmt_parser<'a>(src: &'a str) -> impl Parser<Token, Stmt, Error = Simple<Token>> + Clone + 'a {
    recursive(move |stmt| {
        let fallback = just(Token::Question)
            .ignore_then(err_action_parser(src))
            .or_not();

        let flow = just(Token::Arrow)
            .ignore_then(choice((
                select! { Token::Ident(s) if s == "NEXT" => FlowControl::Next },
                select! { Token::Ident(s) if s == "RET" => FlowControl::Ret },
                err_action_parser(src).map(FlowControl::Err),
            )))
            .or_not();

        let let_stmt = just(Token::Let)
            .ignore_then(select! { Token::Ident(s) if s == "mut" => true }.or_not())
            .then(ident_parser())
            .then(just(Token::Colon).ignore_then(type_parser()).or_not())
            .then_ignore(just(Token::Eq))
            .then(expr_parser(src))
            .then(fallback.clone())
            .then_ignore(just(Token::Semi).or_not())
            .map_with_span(
                move |((((mutable, name), ty), value), fallback_err), range| Stmt::Let {
                    name,
                    mutable: mutable.unwrap_or(false),
                    ty,
                    value,
                    fallback_err,
                    span: to_span(src, range),
                },
            );

        let block = stmt
            .clone()
            .repeated()
            .delimited_by(just(Token::LBrace), just(Token::RBrace));

        let if_stmt = select! { Token::Ident(s) if s == "if" => () }
            .ignore_then(expr_parser(src))
            .then(block.clone())
            .then(
                select! { Token::Ident(s) if s == "else" => () }
                    .ignore_then(block.clone())
                    .or_not(),
            )
            .then_ignore(just(Token::Semi).or_not())
            .map_with_span(move |((cond, then_body), else_body), range| Stmt::If {
                cond,
                then_body,
                else_body,
                span: to_span(src, range),
            });

        let for_stmt = select! { Token::Ident(s) if s == "for" => () }
            .ignore_then(ident_parser())
            .then(just(Token::Comma).ignore_then(ident_parser()).or_not())
            .then_ignore(select! { Token::Ident(s) if s == "in" => () })
            .then(expr_parser(src))
            .then(block)
            .then_ignore(just(Token::Semi).or_not())
            .map_with_span(move |(((item, index), iter), body), range| Stmt::For {
                item,
                index,
                iter,
                body,
                span: to_span(src, range),
            });

        let break_stmt = select! { Token::Ident(s) if s == "break" => () }
            .then_ignore(just(Token::Semi).or_not())
            .map_with_span(move |(), range| Stmt::Break {
                span: to_span(src, range),
            });

        let continue_stmt = select! { Token::Ident(s) if s == "continue" => () }
            .then_ignore(just(Token::Semi).or_not())
            .map_with_span(move |(), range| Stmt::Continue {
                span: to_span(src, range),
            });

        let assign_stmt = choice((ident_parser(), node_tag_parser()))
            .then_ignore(just(Token::Eq))
            .then(expr_parser(src))
            .then_ignore(just(Token::Semi).or_not())
            .map_with_span(move |(name, value), range| Stmt::Assign {
                name,
                value,
                span: to_span(src, range),
            });

        // Standalone flow control (`-> NEXT`, `-> RET`, `-> ERR(401, "...")`) inside `if` / `for` blocks
        let bare_flow_stmt = just(Token::Arrow)
            .ignore_then(choice((
                select! { Token::Ident(s) if s == "NEXT" => FlowControl::Next },
                select! { Token::Ident(s) if s == "RET" => FlowControl::Ret },
                err_action_parser(src).map(FlowControl::Err),
            )))
            .then_ignore(just(Token::Semi).or_not())
            .map_with_span(move |fl, range| Stmt::Expr {
                expr: Expr {
                    kind: ExprKind::Null,
                    span: to_span(src, range.clone()),
                },
                fallback_err: None,
                flow: Some(fl),
                span: to_span(src, range),
            });

        let expr_stmt = expr_parser(src)
            .then(fallback)
            .then(flow)
            .then_ignore(just(Token::Semi).or_not())
            .map_with_span(move |((expr, fallback_err), flow), range| Stmt::Expr {
                expr,
                fallback_err,
                flow,
                span: to_span(src, range),
            });

        choice((
            let_stmt,
            if_stmt,
            for_stmt,
            break_stmt,
            continue_stmt,
            bare_flow_stmt,
            assign_stmt,
            expr_stmt,
        ))
        .labelled("statement")
    })
}

fn extract_interpolations(template: &str) -> Vec<NodeId> {
    let mut ids = Vec::new();
    let mut rest = template;
    while let Some(open) = rest.find("{#") {
        let after = &rest[open + 1..];
        if let Some(close) = after.find('}') {
            let tag = &after[..close];
            if tag.len() >= 2 && tag[1..].chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                ids.push(NodeId::new(tag));
            }
            rest = &after[close + 1..];
        } else {
            break;
        }
    }
    ids
}

pub fn program_parser<'a>(src: &'a str) -> impl Parser<Token, Program, Error = Simple<Token>> + 'a {
    let cfg_var = ident_parser()
        .then(just(Token::Colon).ignore_then(type_parser()).or_not())
        .map_with_span(move |(name, ty), range| CfgVar {
            name,
            ty: ty.unwrap_or(AionType::Str),
            span: to_span(src, range),
        });

    let cfg_node = select! { Token::NodeTag(t) if t == "#CFG" => t }
        .then_ignore(just(Token::Colon))
        .then(ident_parser())
        .then(
            cfg_var
                .separated_by(just(Token::Comma))
                .allow_trailing()
                .delimited_by(just(Token::LBrace), just(Token::RBrace)),
        )
        .map_with_span(move |((id, kind), vars), range| FlatNode {
            id: NodeId::new(id),
            span: to_span(src, range),
            source_file: None,
            module_id: None,
            kind: NodeKind::Cfg(CfgNode { kind, vars }),
        });

    let ext_node = select! { Token::NodeTag(t) if t == "#EXT" => () }
        .ignore_then(just(Token::Colon))
        .ignore_then(ident_parser())
        .then_ignore(just(Token::Eq))
        .then(string_parser())
        .try_map(move |(alias, raw_spec), range| {
            let (module_id, version_req) = raw_spec.split_once('@').ok_or_else(|| {
                Simple::custom(
                    range.clone(),
                    format!("external module spec `{raw_spec}` must follow `org/pkg@version`"),
                )
            })?;
            Ok(FlatNode {
                id: NodeId::new(format!("#EXT:{alias}")),
                span: to_span(src, range),
                source_file: None,
            module_id: None,
                kind: NodeKind::Ext(ExtNode {
                    alias,
                    module_id: module_id.to_string(),
                    version_req: version_req.to_string(),
                    raw_spec,
                }),
            })
        });

    let prop_val = recursive(|prop_val| {
        let list = prop_val
            .clone()
            .separated_by(just(Token::Comma))
            .allow_trailing()
            .delimited_by(just(Token::LBracket), just(Token::RBracket))
            .map(PropValue::List);
        let map_key = choice((string_parser(), ident_parser()));
        let map = map_key
            .then_ignore(just(Token::Colon))
            .then(prop_val)
            .separated_by(just(Token::Comma))
            .allow_trailing()
            .delimited_by(just(Token::LBrace), just(Token::RBrace))
            .map(|pairs| PropValue::Map(pairs.into_iter().collect()));
        choice((
            list,
            map,
            select! { Token::Int(n) => PropValue::Int(n) },
            select! { Token::Float(s) => s }.try_map(|s, span| {
                s.parse::<f64>()
                    .map(PropValue::Float)
                    .map_err(|e| Simple::custom(span, format!("invalid float `{s}`: {e}")))
            }),
            select! { Token::Bool(b) => PropValue::Bool(b) },
            select! { Token::NodeTag(t) => PropValue::Ident(t) },
            string_parser().map(PropValue::Str),
            ident_parser().map(|s| match s.as_str() {
                "on" => PropValue::Bool(true),
                "off" => PropValue::Bool(false),
                _ => PropValue::Ident(s),
            }),
            node_tag_parser().map(PropValue::Ident),
        ))
    });

    let srv_prop = ident_parser()
        .then_ignore(just(Token::Colon))
        .then(prop_val)
        .map_with_span(move |(key, value), range| SrvProp {
            key,
            value,
            span: to_span(src, range),
        });

    let srv_node = select! { Token::NodeTag(t) if t.starts_with("#SRV") => t }
        .then_ignore(just(Token::Colon))
        .then(ident_parser())
        .then(
            srv_prop
                .clone()
                .separated_by(just(Token::Comma))
                .allow_trailing()
                .delimited_by(just(Token::LBracket), just(Token::RBracket)),
        )
        .map_with_span(move |((id, protocol), props), range| FlatNode {
            id: NodeId::new(id),
            span: to_span(src, range),
            source_file: None,
            module_id: None,
            kind: NodeKind::Srv(SrvNode { protocol, props }),
        });

    let mw_node = select! { Token::NodeTag(t) if t.starts_with("#MW") => t }
        .then_ignore(just(Token::Colon))
        .then(ident_parser())
        .then(ident_parser().delimited_by(just(Token::LParen), just(Token::RParen)))
        .then(
            stmt_parser(src)
                .repeated()
                .delimited_by(just(Token::LBrace), just(Token::RBrace)),
        )
        .map_with_span(move |(((id, kind), ctx_param), body), range| FlatNode {
            id: NodeId::new(id),
            span: to_span(src, range),
            source_file: None,
            module_id: None,
            kind: NodeKind::Mw(MwNode {
                kind,
                ctx_param,
                body,
            }),
        });

    let model_node =
        select! { Token::NodeTag(t) if t.starts_with("#M") && !t.starts_with("#MW") => t }
            .then_ignore(just(Token::Colon))
            .then(ident_parser())
            .then(
                field_def_parser(src)
                    .separated_by(just(Token::Comma))
                    .allow_trailing()
                    .delimited_by(just(Token::LBrace), just(Token::RBrace)),
            )
            .map_with_span(move |((id, name), fields), range| FlatNode {
                id: NodeId::new(id),
                span: to_span(src, range),
                source_file: None,
            module_id: None,
                kind: NodeKind::Model(ModelNode { name, fields }),
            });

    let api_in = select! { Token::Ident(s) if s == "IN" => () }
        .ignore_then(
            field_def_parser(src)
                .separated_by(just(Token::Comma))
                .allow_trailing()
                .delimited_by(just(Token::LBrace), just(Token::RBrace)),
        )
        .or_not();

    let api_out = select! { Token::Ident(s) if s == "OUT" => () }
        .ignore_then(
            choice((
                node_tag_parser().map(|id| ApiOutput::ModelRef(NodeId::new(id))),
                field_def_parser(src)
                    .separated_by(just(Token::Comma))
                    .at_least(1)
                    .allow_trailing()
                    .map(ApiOutput::Fields),
                type_parser().map(ApiOutput::Type),
            ))
            .delimited_by(just(Token::LBrace), just(Token::RBrace)),
        )
        .or_not();

    #[derive(Clone)]
    enum ApiBracketItem {
        Mw(String),
        Prop(SrvProp),
    }

    let api_bracket_item = choice((
        srv_prop.clone().map(ApiBracketItem::Prop),
        node_tag_parser().map(ApiBracketItem::Mw),
    ));

    let api_node = select! { Token::NodeTag(t) if t.starts_with("#API") => t }
        .then_ignore(just(Token::Colon))
        .then(node_tag_parser())
        .then_ignore(just(Token::Dot))
        .then(ident_parser().try_map(|m, span| {
            HttpMethod::from_ident(&m).ok_or_else(|| {
                Simple::custom(
                    span,
                    format!("unsupported HTTP method `{m}` (expected GET, POST, PUT, PATCH, DELETE)"),
                )
            })
        }))
        .then(
            string_parser()
                .then(just(Token::Comma).ignore_then(api_bracket_item).repeated())
                .delimited_by(just(Token::LBracket), just(Token::RBracket)),
        )
        .then(api_in)
        .then(api_out)
        .then(
            stmt_parser(src)
                .repeated()
                .delimited_by(just(Token::LBrace), just(Token::RBrace))
                .or_not(),
        )
        .map_with_span(
            move |((((((id, srv_ref), method), (path, items)), input_fields), output), body), range| {
                let mut middlewares = Vec::new();
                let mut props = Vec::new();
                for it in items {
                    match it {
                        ApiBracketItem::Mw(m) => middlewares.push(NodeId::new(m)),
                        ApiBracketItem::Prop(p) => props.push(p),
                    }
                }
                FlatNode {
                    id: NodeId::new(id),
                    span: to_span(src, range),
                    source_file: None,
            module_id: None,
                    kind: NodeKind::Api(ApiNode {
                        srv_ref: NodeId::new(srv_ref),
                        method,
                        path,
                        middlewares,
                        props,
                        input_fields: input_fields.unwrap_or_default(),
                        output,
                        body: body.unwrap_or_default(),
                    }),
                }
            },
        );

    let signal_node =
        select! { Token::NodeTag(t) if t.starts_with("#S") && !t.starts_with("#SRV") => t }
            .then_ignore(just(Token::Colon))
            .then(type_then_eq_parser())
            .then(expr_parser(src))
            .then(
                select! { Token::AtIdent(a) if a == "persist" || a == "sensitive" => a }
                    .repeated(),
            )
            .map_with_span(move |(((id, ty), init), attrs), range| {
                let persist = attrs.iter().any(|a| a == "persist");
                let sensitive = attrs.iter().any(|a| a == "sensitive");
                FlatNode {
                    id: NodeId::new(id),
                    span: to_span(src, range),
                    source_file: None,
            module_id: None,
                    kind: NodeKind::Signal(SignalNode {
                        ty,
                        init,
                        persist,
                        sensitive,
                    }),
                }
            });

    let neg_ui_num = just(Token::Minus).ignore_then(choice((
        select! { Token::Float(s) => s }.try_map(|s, span| {
            s.parse::<f64>()
                .map(|v| UiArg::Float(-v))
                .map_err(|e| Simple::custom(span, format!("invalid float `{s}`: {e}")))
        }),
        select! { Token::Int(n) => UiArg::Int(-n) },
    )));

    let ui_arg_val = choice((
        neg_ui_num,
        select! { Token::Float(s) => s }
            .then_ignore(just(Token::Percent))
            .try_map(|s, span| {
                s.parse::<f64>()
                    .map(UiArg::Percent)
                    .map_err(|e| Simple::custom(span, format!("invalid float `{s}`: {e}")))
            }),
        select! { Token::Int(n) => n }
            .then_ignore(just(Token::Percent))
            .map(|n| UiArg::Percent(n as f64)),
        select! { Token::Float(s) => s }.try_map(|s, span| {
            s.parse::<f64>()
                .map(UiArg::Float)
                .map_err(|e| Simple::custom(span, format!("invalid float `{s}`: {e}")))
        }),
        select! { Token::Int(n) => UiArg::Int(n) },
        select! { Token::Bool(b) => UiArg::Bool(b) },
        select! { Token::HexColor(c) => UiArg::HexColor(c) },
        string_parser().map(UiArg::Str),
        node_tag_parser().map(|t| UiArg::NodeRef(NodeId::new(t))),
        select! { Token::Ident(s) if s == "theme" => () }
            .ignore_then(just(Token::Dot))
            .ignore_then(ident_parser())
            .map(UiArg::ThemeToken),
        select! { Token::Ident(s) if s == "item" => s }
            .then(
                just(Token::Dot)
                    .ignore_then(ident_parser())
                    .repeated()
                    .at_least(1),
            )
            .map_with_span(move |(root, fields), range| {
                let span = to_span(src, range);
                let mut expr = Expr {
                    kind: ExprKind::Ident(root),
                    span,
                };
                for field in fields {
                    expr = Expr {
                        kind: ExprKind::Member {
                            object: Box::new(expr),
                            field,
                        },
                        span,
                    };
                }
                UiArg::Expr(expr)
            }),
        ident_parser()
            .delimited_by(just(Token::LBrace), just(Token::RBrace))
            .map(UiArg::Ident),
        ident_parser().map(UiArg::Ident),
    ));

    let visible_named_ui_arg = select! { Token::Ident(s) if s == "visible" => s }
        .then_ignore(just(Token::Colon))
        .then(expr_parser(src))
        .map(|(key, expr)| {
            let value = match &expr.kind {
                ExprKind::Bool(b) => UiArg::Bool(*b),
                ExprKind::NodeRef(id) => UiArg::NodeRef(id.clone()),
                _ => UiArg::Expr(expr),
            };
            UiArg::Named {
                key,
                value: Box::new(value),
            }
        });

    let named_ui_arg = visible_named_ui_arg.or(ident_parser()
        .then_ignore(just(Token::Colon))
        .then(ui_arg_val.clone())
        .map(|(key, value)| UiArg::Named {
            key,
            value: Box::new(value),
        }));

    let ui_arg = named_ui_arg.or(ui_arg_val.clone());

    let ui_body = choice((
        string_parser()
            .separated_by(just(Token::Comma))
            .at_least(1)
            .allow_trailing()
            .map(|mut strs| {
                if strs.len() == 1 {
                    let template = strs.pop().unwrap();
                    let interpolations = extract_interpolations(&template);
                    UiBody::Text {
                        template,
                        interpolations,
                    }
                } else {
                    UiBody::Options(strs)
                }
            }),
        node_tag_parser()
            .map(NodeId::new)
            .separated_by(just(Token::Comma))
            .allow_trailing()
            .map(|children| {
                if children.is_empty() {
                    UiBody::Empty
                } else {
                    UiBody::Children(children)
                }
            }),
    ))
    .delimited_by(just(Token::LBrace), just(Token::RBrace))
    .or_not()
    .map(|opt| opt.unwrap_or(UiBody::Empty));

    let signal_assign = just(Token::FatArrow)
        .ignore_then(node_tag_parser())
        .then_ignore(just(Token::Eq))
        .then(expr_parser(src))
        .map_with_span(move |(signal, value), range| SignalAssign {
            signal: NodeId::new(signal),
            value,
            span: to_span(src, range),
        });

    let call_action = select! { Token::Ident(s) if s == "CALL" => () }
        .ignore_then(just(Token::LParen))
        .ignore_then(node_tag_parser())
        .then_ignore(just(Token::Comma))
        .then(expr_parser(src))
        .then_ignore(just(Token::RParen))
        .then(signal_assign.or_not())
        .map(|((api, payload), bind)| EventAction::Call {
            api: NodeId::new(api),
            payload,
            bind,
        });

    let toast_action = select! { Token::Ident(s) if s == "TOAST" => () }
        .ignore_then(
            expr_parser(src).delimited_by(just(Token::LParen), just(Token::RParen)),
        )
        .map(|message| EventAction::Toast { message });

    let set_action = node_tag_parser()
        .then_ignore(just(Token::Eq))
        .then(expr_parser(src))
        .map(|(signal, value)| EventAction::Set {
            signal: NodeId::new(signal),
            value,
        });

    let generic_action = ident_parser()
        .then(just(Token::Dot).ignore_then(ident_parser()).or_not())
        .then(
            expr_parser(src)
                .separated_by(just(Token::Comma))
                .allow_trailing()
                .delimited_by(just(Token::LParen), just(Token::RParen)),
        )
        .map(|((head, member), args)| {
            let name = match member {
                Some(m) => format!("{head}.{m}"),
                None => head,
            };
            EventAction::Generic { name, args }
        });

    let single_action = recursive(|single_action| {
        let action_block = single_action
            .clone()
            .then_ignore(just(Token::Semi).or_not())
            .repeated()
            .delimited_by(just(Token::LBrace), just(Token::RBrace));

        let let_action = just(Token::Let)
            .ignore_then(select! { Token::Ident(s) if s == "mut" => true }.or_not())
            .then(ident_parser())
            .then_ignore(just(Token::Eq))
            .then(expr_parser(src))
            .map(|((mutable, name), value)| EventAction::Let {
                name,
                mutable: mutable.unwrap_or(false),
                value,
            });

        let for_action = select! { Token::Ident(s) if s == "for" => () }
            .ignore_then(ident_parser())
            .then(just(Token::Comma).ignore_then(ident_parser()).or_not())
            .then_ignore(select! { Token::Ident(s) if s == "in" => () })
            .then(expr_parser(src))
            .then(action_block.clone())
            .map(|(((item, index), iter), actions)| EventAction::For {
                item,
                index,
                iter,
                actions,
            });

        let if_action = select! { Token::Ident(s) if s == "if" => () }
            .ignore_then(expr_parser(src))
            .then(action_block.clone())
            .then(
                select! { Token::Ident(s) if s == "else" => () }
                    .ignore_then(action_block)
                    .or_not(),
            )
            .map(|((cond, then_actions), else_actions)| EventAction::If {
                cond,
                then_actions,
                else_actions,
            });

        let assign_local_action = ident_parser()
            .then_ignore(just(Token::Eq))
            .then(expr_parser(src))
            .map(|(name, value)| EventAction::AssignLocal { name, value });

        choice((
            let_action,
            for_action,
            if_action,
            call_action.clone(),
            toast_action.clone(),
            set_action.clone(),
            assign_local_action,
            generic_action.clone(),
        ))
    });

    let block_action = single_action
        .clone()
        .then_ignore(just(Token::Semi).or_not())
        .repeated()
        .at_least(1)
        .delimited_by(just(Token::LBrace), just(Token::RBrace))
        .map(|actions| EventAction::Block { actions });

    let event_guard = select! { Token::Ident(s) if s == "if" => () }
        .ignore_then(expr_parser(src))
        .or_not();

    let key_part = select! {
        Token::Ident(s) => s,
        Token::Int(n) => n.to_string(),
    };
    let key_combo = key_part
        .separated_by(just(Token::Plus))
        .at_least(1)
        .delimited_by(just(Token::Lt), just(Token::Gt))
        .map(|parts| parts.join("+"));

    let event_name = select! { Token::AtIdent(ev) => ev }
        .then(key_combo.or_not())
        .map(|(ev, combo)| match combo {
            Some(c) => format!("{ev}:{c}"),
            None => ev,
        });

    let event_handler = event_name
        .then(event_guard)
        .then_ignore(just(Token::Arrow))
        .then(block_action.or(single_action.clone()))
        .map_with_span(move |((event, guard), action), range| EventHandler {
            event,
            action,
            guard,
            span: to_span(src, range),
        });

    let computed_node = select! {
        Token::NodeTag(t) if t.starts_with("#C") && !t.starts_with("#CFG") && !t.starts_with("#CMP") => t
    }
    .then_ignore(just(Token::Colon))
    .then(type_then_eq_parser())
    .then(expr_parser(src))
    .map_with_span(move |((id, ty), expr), range| FlatNode {
        id: NodeId::new(id),
        span: to_span(src, range),
        source_file: None,
            module_id: None,
        kind: NodeKind::Computed(ComputedNode { ty, expr }),
    });

    let enum_node = select! {
        Token::NodeTag(t) if t.starts_with("#E") && !t.starts_with("#EXT") => t
    }
    .then_ignore(just(Token::Colon))
    .then_ignore(select! { Token::Ident(s) if s == "ENUM" => () })
    .then(
        ident_parser()
            .separated_by(just(Token::Comma))
            .allow_trailing()
            .delimited_by(just(Token::LBrace), just(Token::RBrace)),
    )
    .map_with_span(move |(id, variants), range| FlatNode {
        id: NodeId::new(id),
        span: to_span(src, range),
        source_file: None,
            module_id: None,
        kind: NodeKind::Enum(EnumNode { variants }),
    });

    let action_node = select! { Token::NodeTag(t) if t.starts_with("#ACT") => t }
        .then(
            field_def_parser(src)
                .separated_by(just(Token::Comma))
                .allow_trailing()
                .delimited_by(just(Token::LParen), just(Token::RParen))
                .or_not()
                .map(|p| p.unwrap_or_default()),
        )
        .then(
            single_action
                .then_ignore(just(Token::Semi).or_not())
                .repeated()
                .at_least(1)
                .delimited_by(just(Token::LBrace), just(Token::RBrace)),
        )
        .map_with_span(move |((id, params), actions), range| FlatNode {
            id: NodeId::new(id),
            span: to_span(src, range),
            source_file: None,
            module_id: None,
            kind: NodeKind::Action(ActionNode { params, actions }),
        });

    let use_node = select! { Token::NodeTag(t) if t == "#USE" => () }
        .ignore_then(just(Token::Colon).ignore_then(ident_parser()).or_not())
        .then(string_parser())
        .map_with_span(move |(namespace, path), range| {
            let id = match &namespace {
                Some(ns) => NodeId::new(format!("#USE:{ns}:{path}")),
                None => NodeId::new(format!("#USE:{path}")),
            };
            FlatNode {
                id,
                span: to_span(src, range),
                source_file: None,
                module_id: None,
                kind: NodeKind::Use(UseNode {
                    path,
                    namespace,
                    deferred: false,
                    entry: None,
                    depends: Vec::new(),
                }),
            }
        });

    let deferred_use_node = select! { Token::NodeTag(t) if t == "#USE_DEFERRED" => () }
        .ignore_then(just(Token::Colon))
        .ignore_then(ident_parser())
        .then(string_parser())
        .then(
            choice((
                select! { Token::Ident(s) if s == "entry" => () }
                    .ignore_then(just(Token::Colon))
                    .ignore_then(node_tag_parser().map(NodeId::new))
                    .map(|id| (Some(id), None)),
                select! { Token::Ident(s) if s == "depends" => () }
                    .ignore_then(just(Token::Colon))
                    .ignore_then(
                        ident_parser()
                            .separated_by(just(Token::Comma))
                            .allow_trailing()
                            .delimited_by(just(Token::LBracket), just(Token::RBracket)),
                    )
                    .map(|deps| (None, Some(deps))),
            ))
            .repeated(),
        )
        .map_with_span(move |((alias, path), attrs), range| {
            let mut entry = None;
            let mut depends = Vec::new();
            for (e, d) in attrs {
                if let Some(eid) = e {
                    entry = Some(eid);
                }
                if let Some(ds) = d {
                    depends.extend(ds);
                }
            }
            FlatNode {
                id: NodeId::new(format!("#USE_DEFERRED:{alias}")),
                span: to_span(src, range),
                source_file: None,
                module_id: None,
                kind: NodeKind::Use(UseNode {
                    path,
                    namespace: Some(alias),
                    deferred: true,
                    entry,
                    depends,
                }),
            }
        });

    let widget_name = ident_parser()
        .then(just(Token::Dot).ignore_then(ident_parser()).or_not())
        .map(|(a, b)| match b {
            Some(w) => format!("{a}.{w}"),
            None => a,
        });

    let ui_node = select! { Token::NodeTag(t) if t.starts_with("#N") => t }
        .then_ignore(just(Token::Colon))
        .then(widget_name)
        .then(
            ui_arg
                .separated_by(just(Token::Comma))
                .allow_trailing()
                .delimited_by(just(Token::LBracket), just(Token::RBracket)),
        )
        .then(ui_body)
        .then(event_handler.repeated())
        .map_with_span(
            move |((((id, widget), args), body), events), range| FlatNode {
                id: NodeId::new(id),
                span: to_span(src, range),
                source_file: None,
            module_id: None,
                kind: NodeKind::Ui(UiNode {
                    widget,
                    args,
                    body,
                    events,
                }),
            },
        );

    let cmp_param = ident_parser()
        .then_ignore(just(Token::Colon))
        .then(type_parser())
        .then(just(Token::Eq).ignore_then(ui_arg_val).or_not())
        .map_with_span(move |((name, ty), default), range| ComponentParam {
            name,
            ty,
            default,
            span: to_span(src, range),
        });

    let cmp_node = select! { Token::NodeTag(t) if t.starts_with("#CMP") => t }
        .then(
            cmp_param
                .separated_by(just(Token::Comma))
                .allow_trailing()
                .delimited_by(just(Token::LParen), just(Token::RParen)),
        )
        .then(
            ui_node
                .clone()
                .repeated()
                .at_least(1)
                .delimited_by(just(Token::LBrace), just(Token::RBrace)),
        )
        .map_with_span(move |((id, params), nodes), range| {
            let name = id.trim_start_matches('#').to_string();
            FlatNode {
                id: NodeId::new(id),
                span: to_span(src, range),
                source_file: None,
            module_id: None,
                kind: NodeKind::Component(ComponentNode {
                    name,
                    params,
                    nodes,
                }),
            }
        });

    let fn_node = select! { Token::NodeTag(t) if t.starts_with("#FN") => t }
        .then(
            field_def_parser(src)
                .separated_by(just(Token::Comma))
                .allow_trailing()
                .delimited_by(just(Token::LParen), just(Token::RParen)),
        )
        .then(just(Token::Arrow).ignore_then(type_parser()).or_not())
        .then(
            stmt_parser(src)
                .repeated()
                .delimited_by(just(Token::LBrace), just(Token::RBrace)),
        )
        .map_with_span(move |(((id, params), ret_ty), body), range| FlatNode {
            id: NodeId::new(id),
            span: to_span(src, range),
            source_file: None,
            module_id: None,
            kind: NodeKind::Fn(FnNode {
                params,
                ret_ty: ret_ty.unwrap_or(AionType::Any),
                body,
            }),
        });

    let job_node = select! { Token::NodeTag(t) if t.starts_with("#JOB") => t }
        .then_ignore(just(Token::Colon))
        .then(ident_parser())
        .then(
            srv_prop
                .clone()
                .separated_by(just(Token::Comma))
                .allow_trailing()
                .delimited_by(just(Token::LBracket), just(Token::RBracket)),
        )
        .then(
            stmt_parser(src)
                .repeated()
                .delimited_by(just(Token::LBrace), just(Token::RBrace)),
        )
        .map_with_span(move |(((id, kind), props), body), range| FlatNode {
            id: NodeId::new(id),
            span: to_span(src, range),
            source_file: None,
            module_id: None,
            kind: NodeKind::Job(JobNode { kind, props, body }),
        });

    let task_node = select! { Token::NodeTag(t) if t.starts_with("#TASK") => t }
        .then_ignore(just(Token::Colon))
        .then(ident_parser())
        .then(
            srv_prop
                .clone()
                .separated_by(just(Token::Comma))
                .allow_trailing()
                .delimited_by(just(Token::LBracket), just(Token::RBracket)),
        )
        .then(
            stmt_parser(src)
                .repeated()
                .delimited_by(just(Token::LBrace), just(Token::RBrace)),
        )
        .map_with_span(move |(((id, kind), props), body), range| FlatNode {
            id: NodeId::new(id),
            span: to_span(src, range),
            source_file: None,
            module_id: None,
            kind: NodeKind::Task(TaskNode { kind, props, body }),
        });

    let theme_mode_prop = select! { Token::Ident(s) if s == "mode" => () }
        .ignore_then(just(Token::Colon))
        .ignore_then(node_tag_parser().map(NodeId::new))
        .delimited_by(just(Token::LBracket), just(Token::RBracket))
        .or_not();

    let color_val = select! {
        Token::HexColor(c) => c,
        Token::Str(s) => s,
    };

    let theme_token = ident_parser()
        .then_ignore(just(Token::Colon))
        .then(color_val.clone())
        .then(just(Token::Pipe).ignore_then(color_val).or_not())
        .map_with_span(move |((name, light), dark), range| ThemeToken {
            name,
            light,
            dark,
            span: to_span(src, range),
        });

    let theme_node = select! { Token::NodeTag(t) if t == "#THEME" || t.starts_with("#THEME_") => t }
        .then(theme_mode_prop)
        .then(
            theme_token
                .separated_by(just(Token::Comma))
                .allow_trailing()
                .delimited_by(just(Token::LBrace), just(Token::RBrace)),
        )
        .map_with_span(move |((id, mode_signal), tokens), range| FlatNode {
            id: NodeId::new(id),
            span: to_span(src, range),
            source_file: None,
            module_id: None,
            kind: NodeKind::Theme(ThemeNode {
                mode_signal,
                tokens,
            }),
        });

    let tap_index = select! { Token::Ident(s) if s == "index" => () }
        .ignore_then(just(Token::Colon))
        .ignore_then(select! { Token::Int(n) => n })
        .delimited_by(just(Token::LBracket), just(Token::RBracket))
        .or_not();

    let test_tap = select! { Token::Ident(s) if s == "tap" => () }
        .ignore_then(node_tag_parser().map(NodeId::new))
        .then(tap_index)
        .then_ignore(just(Token::Semi).or_not())
        .map_with_span(move |(node, index), range| TestStmt::Tap {
            node,
            index,
            span: to_span(src, range),
        });

    let test_change = select! { Token::Ident(s) if s == "change" => () }
        .ignore_then(node_tag_parser().map(NodeId::new))
        .then_ignore(just(Token::Eq))
        .then(expr_parser(src))
        .then_ignore(just(Token::Semi).or_not())
        .map_with_span(move |(node, value), range| TestStmt::Change {
            node,
            value,
            span: to_span(src, range),
        });

    let test_tick = select! { Token::Ident(s) if s == "tick" => () }
        .ignore_then(select! { Token::Int(n) => n }.or_not())
        .then_ignore(just(Token::Semi).or_not())
        .map_with_span(move |count, range| TestStmt::Tick {
            count: count.unwrap_or(1),
            span: to_span(src, range),
        });

    let test_nav = select! { Token::Ident(s) if s == "nav" => () }
        .ignore_then(node_tag_parser().map(NodeId::new))
        .then_ignore(just(Token::Semi).or_not())
        .map_with_span(move |target, range| TestStmt::Nav {
            target,
            span: to_span(src, range),
        });

    let test_run = select! { Token::Ident(s) if s == "run" => () }
        .ignore_then(node_tag_parser().map(NodeId::new))
        .then(
            expr_parser(src)
                .separated_by(just(Token::Comma))
                .allow_trailing()
                .delimited_by(just(Token::LParen), just(Token::RParen))
                .or_not()
                .map(|a| a.unwrap_or_default()),
        )
        .then_ignore(just(Token::Semi).or_not())
        .map_with_span(move |(action, args), range| TestStmt::Run {
            action,
            args,
            span: to_span(src, range),
        });

    let test_set = select! { Token::Ident(s) if s == "set" => () }
        .ignore_then(node_tag_parser().map(NodeId::new))
        .then_ignore(just(Token::Eq))
        .then(expr_parser(src))
        .then_ignore(just(Token::Semi).or_not())
        .map_with_span(move |(signal, value), range| TestStmt::Set {
            signal,
            value,
            span: to_span(src, range),
        });

    let test_mock_ext = select! { Token::Ident(s) if s == "mock" => () }
        .ignore_then(select! { Token::Ident(s) if s == "ext" => () })
        .ignore_then(string_parser())
        .then_ignore(just(Token::FatArrow))
        .then(expr_parser(src))
        .then_ignore(just(Token::Semi).or_not())
        .map_with_span(move |(target, value), range| TestStmt::MockExt {
            target,
            value,
            once: false,
            span: to_span(src, range),
        });

    let test_provide_ext = select! { Token::Ident(s) if s == "provide" => () }
        .ignore_then(select! {
            Token::Ident(s) if s == "ext" => false,
            Token::Ident(s) if s == "ext_once" => true,
        })
        .then(string_parser())
        .then_ignore(just(Token::FatArrow))
        .then(expr_parser(src))
        .then_ignore(just(Token::Semi).or_not())
        .map_with_span(move |((once, target), value), range| TestStmt::MockExt {
            target,
            value,
            once,
            span: to_span(src, range),
        });

    let test_provide_clock = select! { Token::Ident(s) if s == "provide" => () }
        .ignore_then(select! { Token::Ident(s) if s == "clock" => () })
        .ignore_then(expr_parser(src))
        .then_ignore(just(Token::Semi).or_not())
        .map_with_span(move |value, range| TestStmt::ProvideClock {
            value,
            span: to_span(src, range),
        });

    let test_provide_fs = select! { Token::Ident(s) if s == "provide" => () }
        .ignore_then(select! { Token::Ident(s) if s == "fs" => () })
        .ignore_then(string_parser())
        .then_ignore(just(Token::FatArrow))
        .then(expr_parser(src))
        .then_ignore(just(Token::Semi).or_not())
        .map_with_span(move |(path, content), range| TestStmt::ProvideFs {
            path,
            content,
            span: to_span(src, range),
        });

    let test_provide_env = select! { Token::Ident(s) if s == "provide" => () }
        .ignore_then(select! { Token::Ident(s) if s == "env" => () })
        .ignore_then(string_parser())
        .then_ignore(just(Token::FatArrow))
        .then(expr_parser(src))
        .then_ignore(just(Token::Semi).or_not())
        .map_with_span(move |(key, value), range| TestStmt::ProvideEnv {
            key,
            value,
            span: to_span(src, range),
        });

    let test_forall = select! { Token::Ident(s) if s == "forall" => () }
        .ignore_then(
            field_def_parser(src)
                .separated_by(just(Token::Comma))
                .at_least(1)
                .allow_trailing(),
        )
        .then_ignore(just(Token::Semi).or_not())
        .map_with_span(move |vars, range| TestStmt::Forall {
            vars,
            span: to_span(src, range),
        });

    let test_assert = select! { Token::Ident(s) if s == "assert" => () }
        .ignore_then(expr_parser(src))
        .then_ignore(just(Token::Semi).or_not())
        .map_with_span(move |expr, range| TestStmt::Assert {
            expr,
            span: to_span(src, range),
        });

    let test_api_call = select! { Token::Ident(s) if s == "call" => () }
        .ignore_then(ident_parser().try_map(|m, span| {
            HttpMethod::from_ident(&m).ok_or_else(|| {
                Simple::custom(
                    span,
                    format!("unsupported HTTP method `{m}` in #TEST (expected GET, POST, PUT, PATCH, DELETE)"),
                )
            })
        }))
        .then(string_parser())
        .then(expr_parser(src).or_not())
        .then(
            select! { Token::Ident(s) if s == "headers" => () }
                .ignore_then(expr_parser(src))
                .or_not(),
        )
        .then_ignore(just(Token::FatArrow))
        .then_ignore(select! { Token::Ident(s) if s == "status" => () })
        .then(select! { Token::Int(n) => n as i32 })
        .then_ignore(just(Token::Semi).or_not())
        .map_with_span(
            move |((((method, path), payload), headers), expect_status), range| TestStmt::ApiCall {
                method,
                path,
                payload,
                headers,
                expect_status,
                span: to_span(src, range),
            },
        );

    let test_stmt = choice((
        test_tap,
        test_change,
        test_tick,
        test_nav,
        test_run,
        test_set,
        test_provide_ext,
        test_provide_clock,
        test_provide_fs,
        test_provide_env,
        test_forall,
        test_mock_ext,
        test_assert,
        test_api_call,
    ));

    let test_props = srv_prop
        .clone()
        .separated_by(just(Token::Comma))
        .allow_trailing()
        .delimited_by(just(Token::LBracket), just(Token::RBracket))
        .or_not()
        .map(|p| p.unwrap_or_default());

    let test_node = select! { Token::NodeTag(t) if t.starts_with("#TEST") => t }
        .then_ignore(just(Token::Colon))
        .then(ident_parser())
        .then(test_props)
        .then(
            test_stmt
                .repeated()
                .delimited_by(just(Token::LBrace), just(Token::RBrace)),
        )
        .map_with_span(move |(((id, kind), props), steps), range| FlatNode {
            id: NodeId::new(id),
            span: to_span(src, range),
            source_file: None,
            module_id: None,
            kind: NodeKind::Test(TestNode { kind, props, steps }),
        });

    let top_node = choice((
        cfg_node,
        ext_node,
        use_node,
        deferred_use_node,
        srv_node,
        mw_node,
        api_node,
        fn_node,
    ))
    .or(choice((
        job_node,
        task_node,
        enum_node,
        model_node,
        signal_node,
        computed_node,
        action_node,
        cmp_node,
        theme_node,
        test_node,
        ui_node,
    )));

    top_node.repeated().then_ignore(end()).map(Program::new)
}
