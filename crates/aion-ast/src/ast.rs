use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;

use crate::diagnostic::Span;
use crate::types::AionType;

/// Node prefix category in AION's flat graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NodePrefix {
    Cfg,
    Ext,
    Use,
    Srv,
    Mw,
    Api,
    Fn,
    Job,
    Task,
    Enum,
    Model,
    Signal,
    Computed,
    Action,
    Component,
    Theme,
    Test,
    Ui,
}

impl fmt::Display for NodePrefix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NodePrefix::Cfg => write!(f, "CFG"),
            NodePrefix::Ext => write!(f, "EXT"),
            NodePrefix::Use => write!(f, "USE"),
            NodePrefix::Srv => write!(f, "SRV"),
            NodePrefix::Mw => write!(f, "MW"),
            NodePrefix::Api => write!(f, "API"),
            NodePrefix::Fn => write!(f, "FN"),
            NodePrefix::Job => write!(f, "JOB"),
            NodePrefix::Task => write!(f, "TASK"),
            NodePrefix::Enum => write!(f, "E"),
            NodePrefix::Model => write!(f, "M"),
            NodePrefix::Signal => write!(f, "S"),
            NodePrefix::Computed => write!(f, "C"),
            NodePrefix::Action => write!(f, "ACT"),
            NodePrefix::Component => write!(f, "CMP"),
            NodePrefix::Theme => write!(f, "THEME"),
            NodePrefix::Test => write!(f, "TEST"),
            NodePrefix::Ui => write!(f, "N"),
        }
    }
}

/// Canonical identifier for any flat node (e.g. `#CFG`, `#EXT:db`, `#SRV0`, `#API0`, `#N3`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct NodeId(pub String);

impl NodeId {
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if !trimmed.starts_with('#') || trimmed.len() < 2 {
            return Err(format!("invalid node id `{trimmed}`: must start with `#`"));
        }
        Ok(Self(trimmed.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Infers the node prefix category from its canonical string.
    pub fn prefix(&self) -> Option<NodePrefix> {
        let body = self.0.strip_prefix('#')?;
        if body == "CFG" || body.starts_with("CFG:") {
            Some(NodePrefix::Cfg)
        } else if body == "EXT" || body.starts_with("EXT:") {
            Some(NodePrefix::Ext)
        } else if body == "USE"
            || body.starts_with("USE:")
            || body == "USE_DEFERRED"
            || body.starts_with("USE_DEFERRED:")
        {
            Some(NodePrefix::Use)
        } else if body.starts_with("SRV") {
            Some(NodePrefix::Srv)
        } else if body.starts_with("MW") {
            Some(NodePrefix::Mw)
        } else if body.starts_with("API") {
            Some(NodePrefix::Api)
        } else if body.starts_with("FN") {
            Some(NodePrefix::Fn)
        } else if body.starts_with("JOB") {
            Some(NodePrefix::Job)
        } else if body.starts_with("TASK") {
            Some(NodePrefix::Task)
        } else if body.starts_with("ACT") {
            Some(NodePrefix::Action)
        } else if body.starts_with("CMP") {
            Some(NodePrefix::Component)
        } else if body == "THEME" || body.starts_with("THEME") {
            Some(NodePrefix::Theme)
        } else if body.starts_with("TEST") {
            Some(NodePrefix::Test)
        } else if body.starts_with('C')
            && body.len() >= 2
            && body[1..].chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            Some(NodePrefix::Computed)
        } else if body.starts_with('E')
            && !body.starts_with("EXT")
            && body.len() >= 2
            && body[1..].chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            Some(NodePrefix::Enum)
        } else if body.starts_with('M')
            && body[1..].chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            Some(NodePrefix::Model)
        } else if body.starts_with('S')
            && body[1..].chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            Some(NodePrefix::Signal)
        } else if body.starts_with('N')
            && body[1..].chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            Some(NodePrefix::Ui)
        } else {
            None
        }
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Complete flat-graph AION program.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Program {
    pub nodes: Vec<FlatNode>,
}

impl Program {
    pub fn new(nodes: Vec<FlatNode>) -> Self {
        Self { nodes }
    }

    pub fn get(&self, id: &NodeId) -> Option<&FlatNode> {
        self.nodes.iter().find(|n| &n.id == id)
    }

    pub fn get_mut(&mut self, id: &NodeId) -> Option<&mut FlatNode> {
        self.nodes.iter_mut().find(|n| &n.id == id)
    }

    pub fn index_map(&self) -> HashMap<&NodeId, &FlatNode> {
        self.nodes.iter().map(|n| (&n.id, n)).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlatNode {
    pub id: NodeId,
    pub span: Span,
    pub kind: NodeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_file: Option<String>,
    /// Deferred module ownership (`None` = `core`, `Some("sales")` = deferred module `sales`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module_id: Option<String>,
}

impl FlatNode {
    pub fn new(id: NodeId, span: Span, kind: NodeKind) -> Self {
        Self {
            id,
            span,
            kind,
            source_file: None,
            module_id: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "node_type", rename_all = "snake_case")]
pub enum NodeKind {
    Cfg(CfgNode),
    Ext(ExtNode),
    Use(UseNode),
    Srv(SrvNode),
    Mw(MwNode),
    Enum(EnumNode),
    Model(ModelNode),
    Api(ApiNode),
    Fn(FnNode),
    Job(JobNode),
    Task(TaskNode),
    Signal(SignalNode),
    Computed(ComputedNode),
    Action(ActionNode),
    Component(ComponentNode),
    Theme(ThemeNode),
    Test(TestNode),
    Ui(UiNode),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComputedNode {
    pub ty: AionType,
    pub expr: Expr,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionNode {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<FieldDef>,
    pub actions: Vec<EventAction>,
}

/// Declarative design tokens node: `#THEME[mode:#S_dark]? { primary: #2563EB | #60A5FA, ... }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeNode {
    /// Optional `bool` signal/computed ID toggling dark palette (`true` = dark, `false` = light).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_signal: Option<NodeId>,
    pub tokens: Vec<ThemeToken>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeToken {
    pub name: String,
    pub light: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dark: Option<String>,
    pub span: Span,
}

/// First-class declarative test block: `#TEST_name:UI { ... }`, `#TEST_name:API { ... }`,
/// or `#TEST_name:PROP[cases:64, seed:42] { forall ...; ... }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TestNode {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub props: Vec<SrvProp>,
    pub steps: Vec<TestStmt>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "step_kind", rename_all = "snake_case")]
pub enum TestStmt {
    Tap {
        node: NodeId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<i64>,
        span: Span,
    },
    Change {
        node: NodeId,
        value: Expr,
        span: Span,
    },
    Tick {
        count: i64,
        span: Span,
    },
    Nav {
        target: NodeId,
        span: Span,
    },
    Run {
        action: NodeId,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        args: Vec<Expr>,
        span: Span,
    },
    Set {
        signal: NodeId,
        value: Expr,
        span: Span,
    },
    MockExt {
        target: String,
        value: Expr,
        #[serde(default, skip_serializing_if = "is_false")]
        once: bool,
        span: Span,
    },
    ProvideClock {
        value: Expr,
        span: Span,
    },
    ProvideFs {
        path: String,
        content: Expr,
        span: Span,
    },
    ProvideEnv {
        key: String,
        value: Expr,
        span: Span,
    },
    Forall {
        vars: Vec<FieldDef>,
        span: Span,
    },
    Assert {
        expr: Expr,
        span: Span,
    },
    ApiCall {
        method: HttpMethod,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payload: Option<Expr>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        headers: Option<Expr>,
        expect_status: i32,
        span: Span,
    },
}

/// Nominal flat enum node: `#E_Status:ENUM{Idle, Loading, Done, Error}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnumNode {
    pub variants: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComponentParam {
    pub name: String,
    pub ty: AionType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<UiArg>,
    #[serde(default)]
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComponentNode {
    pub name: String,
    pub params: Vec<ComponentParam>,
    pub nodes: Vec<FlatNode>,
}

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UseNode {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub deferred: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<NodeId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CfgNode {
    pub kind: String,
    pub vars: Vec<CfgVar>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CfgVar {
    pub name: String,
    pub ty: AionType,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtNode {
    pub alias: String,
    pub module_id: String,
    pub version_req: String,
    pub raw_spec: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SrvNode {
    pub protocol: String,
    pub props: Vec<SrvProp>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SrvProp {
    pub key: String,
    pub value: PropValue,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PropValue {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    Ident(String),
    List(Vec<PropValue>),
    Map(std::collections::BTreeMap<String, PropValue>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MwNode {
    pub kind: String,
    pub ctx_param: String,
    pub body: Vec<Stmt>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelNode {
    pub name: String,
    pub fields: Vec<FieldDef>,
}

/// Declarative validation or default constraint on a model / input field:
/// e.g. `min:0`, `max:150`, `min_len:2`, `max_len:80`, `pattern:"^..."`, `default:18`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldConstraint {
    pub key: String,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldDef {
    pub name: String,
    pub ty: AionType,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constraints: Vec<FieldConstraint>,
    pub span: Span,
}

impl FieldDef {
    /// Returns the explicit Protobuf field tag declared via `[tag:N]` or `@tag(N)`, if any.
    pub fn proto_tag(&self) -> Option<u32> {
        self.constraints.iter().find_map(|c| {
            if c.key == "tag" {
                match &c.value.kind {
                    ExprKind::Int(n) if *n > 0 && *n <= 536_870_911 => Some(*n as u32),
                    _ => None,
                }
            } else {
                None
            }
        })
    }

    /// Returns the effective Protobuf field tag, falling back to `index + 1` when not explicitly set.
    pub fn effective_proto_tag(&self, index: usize) -> u32 {
        self.proto_tag().unwrap_or((index + 1) as u32)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl HttpMethod {
    pub fn from_ident(s: &str) -> Option<Self> {
        match s {
            "GET" => Some(Self::Get),
            "POST" => Some(Self::Post),
            "PUT" => Some(Self::Put),
            "PATCH" => Some(Self::Patch),
            "DELETE" => Some(Self::Delete),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "out_kind", content = "value", rename_all = "snake_case")]
pub enum ApiOutput {
    ModelRef(NodeId),
    Fields(Vec<FieldDef>),
    Type(AionType),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApiNode {
    pub srv_ref: NodeId,
    pub method: HttpMethod,
    pub path: String,
    pub middlewares: Vec<NodeId>,
    #[serde(default)]
    pub props: Vec<SrvProp>,
    pub input_fields: Vec<FieldDef>,
    pub output: Option<ApiOutput>,
    pub body: Vec<Stmt>,
}

/// Flat reusable typed backend function: `#FN_name(p:T, ...) -> RetT { ... }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FnNode {
    pub params: Vec<FieldDef>,
    pub ret_ty: AionType,
    pub body: Vec<Stmt>,
}

/// Scheduled backend job: `#JOB_name:CRON[schedule:"...", overlap:skip] { ... }` or `EVERY[interval:"12h"]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobNode {
    pub kind: String,
    pub props: Vec<SrvProp>,
    pub body: Vec<Stmt>,
}

/// CLI-invocable backend task: `#TASK_name:CLI[flag:"--manual-sync", desc:"..."] { ... }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskNode {
    pub kind: String,
    pub props: Vec<SrvProp>,
    pub body: Vec<Stmt>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SignalNode {
    pub ty: AionType,
    pub init: Expr,
    #[serde(default)]
    pub persist: bool,
    #[serde(default)]
    pub sensitive: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiNode {
    pub widget: String,
    pub args: Vec<UiArg>,
    pub body: UiBody,
    pub events: Vec<EventHandler>,
}

impl UiNode {
    /// Returns the value of a UI argument by canonical `key` (named `key:value`),
    /// falling back to the `positional_idx`-th positional (unnamed) argument.
    pub fn get_arg(&self, key: &str, positional_idx: usize) -> Option<&UiArg> {
        for arg in &self.args {
            if let UiArg::Named { key: k, value } = arg {
                if k == key {
                    return Some(value.as_ref());
                }
            }
        }
        self.args
            .iter()
            .filter(|a| !matches!(a, UiArg::Named { .. }))
            .nth(positional_idx)
    }

    /// Returns the `#N_actions` node referenced by `LIST[swipe_start:#N_x]` (reveal on swipe right).
    pub fn swipe_start(&self) -> Option<&NodeId> {
        match self.get_named("swipe_start") {
            Some(UiArg::NodeRef(id)) => Some(id),
            _ => None,
        }
    }

    /// Returns the `#N_actions` node referenced by `LIST[swipe_end:#N_x]` (reveal on swipe left).
    pub fn swipe_end(&self) -> Option<&NodeId> {
        match self.get_named("swipe_end") {
            Some(UiArg::NodeRef(id)) => Some(id),
            _ => None,
        }
    }

    /// Returns the signal bound to a dynamic `LIST` (`bind:#S_x` or legacy positional `#S_x`).
    pub fn list_bind_signal(&self) -> Option<&NodeId> {
        self.all_arg_values().into_iter().find_map(|a| match a {
            UiArg::NodeRef(r)
                if matches!(r.prefix(), Some(NodePrefix::Signal | NodePrefix::Computed)) =>
            {
                Some(r)
            }
            _ => None,
        })
    }

    /// Returns the value of an explicitly named `key:value` argument.
    pub fn get_named(&self, key: &str) -> Option<&UiArg> {
        for arg in &self.args {
            if let UiArg::Named { key: k, value } = arg {
                if k == key {
                    return Some(value.as_ref());
                }
            }
        }
        None
    }

    /// Returns `true` if a boolean flag (e.g. `scroll` or `noscroll`) is enabled either
    /// as a bare positional identifier or as a named `flag:true` / `flag:on` argument.
    pub fn has_flag(&self, name: &str) -> bool {
        for arg in &self.args {
            match arg {
                UiArg::Ident(s) if s == name => return true,
                UiArg::Named { key, value } if key == name => {
                    return match value.as_ref() {
                        UiArg::Bool(b) => *b,
                        UiArg::Ident(s) => s == "true" || s == "on",
                        UiArg::Int(n) => *n != 0,
                        _ => true,
                    };
                }
                _ => {}
            }
        }
        false
    }

    /// Sets a named or positional property on this UI node.
    pub fn set_prop(&mut self, key: &str, value: UiArg) {
        for arg in &mut self.args {
            if let UiArg::Named { key: k, value: v } = arg {
                if k == key {
                    *v = Box::new(value);
                    return;
                }
            }
        }
        let has_any_named = self.args.iter().any(|a| matches!(a, UiArg::Named { .. }));
        if !has_any_named {
            if let Some(spec) = crate::spec::base_widget_spec(&self.widget) {
                if let Some(pos) = spec.positional_keys.iter().position(|&k| k == key) {
                    if pos < self.args.len() {
                        self.args[pos] = value;
                        return;
                    }
                }
            }
        }
        self.args.push(UiArg::Named {
            key: key.to_string(),
            value: Box::new(value),
        });
    }

    /// Iterates over all UI argument values, unwrapping `UiArg::Named`.
    pub fn all_arg_values(&self) -> Vec<&UiArg> {
        self.args
            .iter()
            .map(|a| match a {
                UiArg::Named { value, .. } => value.as_ref(),
                other => other,
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "arg_kind", content = "value", rename_all = "snake_case")]
pub enum UiArg {
    Int(i64),
    Float(f64),
    Percent(f64),
    Bool(bool),
    HexColor(String),
    Ident(String),
    Str(String),
    NodeRef(NodeId),
    /// Reference to a `#THEME` design token (e.g. `theme.primary`).
    ThemeToken(String),
    /// General expression argument (e.g. `visible:item.uid != #S_uid && LOWER(item.email) != #S_email_norm`).
    Expr(Expr),
    Named {
        key: String,
        value: Box<UiArg>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "body_kind", content = "value", rename_all = "snake_case")]
pub enum UiBody {
    Empty,
    Children(Vec<NodeId>),
    Text {
        template: String,
        interpolations: Vec<NodeId>,
    },
    Options(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventHandler {
    pub event: String,
    pub action: EventAction,
    /// Optional `if <expr>` guard evaluated before running the action.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guard: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action_kind", rename_all = "snake_case")]
pub enum EventAction {
    Call {
        api: NodeId,
        payload: Expr,
        bind: Option<SignalAssign>,
    },
    Toast {
        message: Expr,
    },
    Set {
        signal: NodeId,
        value: Expr,
    },
    Generic {
        name: String,
        args: Vec<Expr>,
    },
    Block {
        actions: Vec<EventAction>,
    },
    For {
        item: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<String>,
        iter: Expr,
        actions: Vec<EventAction>,
    },
    Let {
        name: String,
        #[serde(default)]
        mutable: bool,
        value: Expr,
    },
    AssignLocal {
        name: String,
        value: Expr,
    },
    If {
        cond: Expr,
        then_actions: Vec<EventAction>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        else_actions: Option<Vec<EventAction>>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SignalAssign {
    pub signal: NodeId,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "stmt_kind", rename_all = "snake_case")]
pub enum Stmt {
    Let {
        name: String,
        #[serde(default)]
        mutable: bool,
        ty: Option<AionType>,
        value: Expr,
        fallback_err: Option<ErrAction>,
        span: Span,
    },
    Assign {
        name: String,
        value: Expr,
        span: Span,
    },
    If {
        cond: Expr,
        then_body: Vec<Stmt>,
        else_body: Option<Vec<Stmt>>,
        span: Span,
    },
    For {
        item: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<String>,
        iter: Expr,
        body: Vec<Stmt>,
        span: Span,
    },
    Break {
        span: Span,
    },
    Continue {
        span: Span,
    },
    Expr {
        expr: Expr,
        fallback_err: Option<ErrAction>,
        flow: Option<FlowControl>,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "flow_kind", content = "value", rename_all = "snake_case")]
pub enum FlowControl {
    Next,
    Ret,
    Err(ErrAction),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrAction {
    pub status: i32,
    pub message: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    /// Null-coalescing operator `??` (evaluates RHS only when LHS is `null`).
    Coalesce,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "expr_kind", content = "value", rename_all = "snake_case")]
pub enum ExprKind {
    Int(i64),
    Float(f64),
    Str(String),
    Bool(bool),
    Null,
    Ident(String),
    NodeRef(NodeId),
    Member {
        object: Box<Expr>,
        field: String,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    Object(Vec<(String, Expr)>),
    List(Vec<Expr>),
    Binary {
        op: BinaryOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Ternary {
        cond: Box<Expr>,
        then_expr: Box<Expr>,
        else_expr: Box<Expr>,
    },
    Not(Box<Expr>),
}
