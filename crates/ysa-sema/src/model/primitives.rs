use crate::{CanonicalPath, ModuleKey};
use std::{
    collections::HashMap,
    hash::{Hash, Hasher},
    sync::Arc,
};
use ysa_diagnostics::Span;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Semantic binary op alternatives.
pub enum BinaryOp {
    /// Represents the add semantic form.
    Add,
    /// Represents the sub semantic form.
    Sub,
    /// Represents the mul semantic form.
    Mul,
    /// Represents the div semantic form.
    Div,
    /// Represents the rem semantic form.
    Rem,
    /// Represents the float add semantic form.
    FloatAdd,
    /// Represents the float sub semantic form.
    FloatSub,
    /// Represents the float mul semantic form.
    FloatMul,
    /// Represents the float div semantic form.
    FloatDiv,
    /// Represents the float rem semantic form.
    FloatRem,
    /// Represents the add wrap semantic form.
    AddWrap,
    /// Represents the sub wrap semantic form.
    SubWrap,
    /// Represents the mul wrap semantic form.
    MulWrap,
    /// Represents the bit and semantic form.
    BitAnd,
    /// Represents the bit or semantic form.
    BitOr,
    /// Represents the bit xor semantic form.
    BitXor,
    /// Represents the bit shl semantic form.
    BitShl,
    /// Represents the bit shr semantic form.
    BitShr,
    /// Represents the bit rot l semantic form.
    BitRotL,
    /// Represents the bit rot r semantic form.
    BitRotR,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Semantic compare op alternatives.
pub enum CompareOp {
    /// Represents the lt semantic form.
    Lt,
    /// Represents the le semantic form.
    Le,
    /// Represents the eq semantic form.
    Eq,
    /// Represents the float lt semantic form.
    FloatLt,
    /// Represents the float le semantic form.
    FloatLe,
    /// Represents the float eq semantic form.
    FloatEq,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Semantic allocator kind alternatives.
pub enum AllocatorKind {
    /// Represents the c semantic form.
    C,
    /// Represents the arena semantic form.
    Arena,
    /// Represents the gc semantic form.
    Gc,
    /// Represents the stack semantic form.
    Stack,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Semantic abi kind alternatives.
pub enum AbiKind {
    /// Represents the c semantic form.
    C,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// GC interaction policy for a native extern declaration.
pub enum ExternGcMode {
    /// GC-managed values may not cross the native boundary.
    Safe,
    /// GC-managed values are borrowed for the dynamic duration of the call.
    UnsafeBorrow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Lifetime contract for callback parameters of a native extern declaration.
pub enum ExternCallbackMode {
    /// Native code may invoke callbacks only during the dynamic call.
    Borrowed,
    /// Native code may retain callbacks and explicitly allocated userdata after return.
    Retained,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Semantic target kind value alternatives.
pub enum TargetKindValue {
    /// Represents the native semantic form.
    Native,
    /// Represents the java script semantic form.
    JavaScript,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Semantic target arch value alternatives.
pub enum TargetArchValue {
    /// Represents the none semantic form.
    None,
    /// Represents the x86 64 semantic form.
    X86_64,
    /// Represents the aarch64 semantic form.
    Aarch64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Semantic target os value alternatives.
pub enum TargetOsValue {
    /// Represents the none semantic form.
    None,
    /// Represents the linux semantic form.
    Linux,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Semantic module id representation.
pub struct ModuleId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Semantic container id representation.
pub struct ContainerId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Semantic decl id representation.
pub struct DeclId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Semantic expr id representation.
pub struct ExprId(pub u32);

#[derive(Clone, Debug)]
/// Semantic aggregate key representation.
pub struct AggregateKey {
    /// The `module` component of this semantic value.
    pub module: ModuleKey,
    /// The `decl_id` component of this semantic value.
    pub decl_id: DeclId,
    /// Stable identity for a generated aggregate whose declaration id may be reified independently.
    pub generated_identity: Option<CanonicalPath>,
}

impl PartialEq for AggregateKey {
    fn eq(&self, other: &Self) -> bool {
        match (&self.generated_identity, &other.generated_identity) {
            (Some(left), Some(right)) => left == right,
            (None, None) => self.module == other.module && self.decl_id == other.decl_id,
            _ => false,
        }
    }
}

impl Eq for AggregateKey {}

impl Hash for AggregateKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match &self.generated_identity {
            Some(identity) => {
                1_u8.hash(state);
                identity.hash(state);
            }
            None => {
                0_u8.hash(state);
                self.module.hash(state);
                self.decl_id.hash(state);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Semantic symbol representation.
pub struct Symbol(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Semantic name representation.
pub struct Name {
    /// The `symbol` component of this semantic value.
    pub symbol: Symbol,
    /// The `span` component of this semantic value.
    pub span: Span,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
/// Semantic symbol interner representation.
pub struct SymbolInterner {
    symbols: HashMap<Arc<str>, Symbol>,
    strings: Vec<Arc<str>>,
}

impl SymbolInterner {
    /// Performs the `new` operation for this semantic value.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Interns text and returns its stable symbol.
    ///
    /// # Panics
    ///
    /// Panics with a clear message if more than [`u32::MAX`] symbols are interned.
    pub fn intern(&mut self, text: &str) -> Symbol {
        if let Some(symbol) = self.symbols.get(text) {
            return *symbol;
        }

        let symbol_index = u32::try_from(self.strings.len()).unwrap_or_else(|_| {
            panic!(
                "symbol interner exhausted while interning `{text}`; maximum supported symbols is {}",
                u32::MAX
            )
        });
        let text: Arc<str> = Arc::from(text);
        let symbol = Symbol(symbol_index);
        self.strings.push(Arc::clone(&text));
        self.symbols.insert(text, symbol);
        symbol
    }

    /// Performs the `name` operation for this semantic value.
    pub fn name(&mut self, text: &str, span: Span) -> Name {
        Name {
            symbol: self.intern(text),
            span,
        }
    }

    /// Performs the `get` operation for this semantic value.
    #[must_use]
    pub fn get(&self, text: &str) -> Option<Symbol> {
        self.symbols.get(text).copied()
    }

    /// Performs the `resolve` operation for this semantic value.
    pub fn resolve(&self, symbol: Symbol) -> Option<&str> {
        self.strings.get(symbol.0 as usize).map(AsRef::as_ref)
    }
}
