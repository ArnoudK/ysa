//! Source operators lower to the same semantic operations in every execution mode.

use crate::{BinaryOp, CompareOp};
use ysa_syntax as syntax;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LoweredBinarySyntax {
    Binary(BinaryOp),
    Compare(CompareOp),
    /// `!=` and `!=.` are the negation of the equality comparison.
    NegatedCompare(CompareOp),
}

pub(crate) fn lower_binary_syntax(op: syntax::BinaryOpSyntax) -> LoweredBinarySyntax {
    use syntax::BinaryOpSyntax as Syntax;

    match op {
        Syntax::Eq => LoweredBinarySyntax::Compare(CompareOp::Eq),
        Syntax::Ne => LoweredBinarySyntax::NegatedCompare(CompareOp::Eq),
        Syntax::Lt => LoweredBinarySyntax::Compare(CompareOp::Lt),
        Syntax::Le => LoweredBinarySyntax::Compare(CompareOp::Le),
        Syntax::Gt => LoweredBinarySyntax::Compare(CompareOp::Gt),
        Syntax::Ge => LoweredBinarySyntax::Compare(CompareOp::Ge),
        Syntax::FloatEq => LoweredBinarySyntax::Compare(CompareOp::FloatEq),
        Syntax::FloatNe => LoweredBinarySyntax::NegatedCompare(CompareOp::FloatEq),
        Syntax::FloatLt => LoweredBinarySyntax::Compare(CompareOp::FloatLt),
        Syntax::FloatLe => LoweredBinarySyntax::Compare(CompareOp::FloatLe),
        Syntax::FloatGt => LoweredBinarySyntax::Compare(CompareOp::FloatGt),
        Syntax::FloatGe => LoweredBinarySyntax::Compare(CompareOp::FloatGe),
        Syntax::Add => LoweredBinarySyntax::Binary(BinaryOp::Add),
        Syntax::Sub => LoweredBinarySyntax::Binary(BinaryOp::Sub),
        Syntax::Mul => LoweredBinarySyntax::Binary(BinaryOp::Mul),
        Syntax::Div => LoweredBinarySyntax::Binary(BinaryOp::Div),
        Syntax::Rem => LoweredBinarySyntax::Binary(BinaryOp::Rem),
        Syntax::FloatAdd => LoweredBinarySyntax::Binary(BinaryOp::FloatAdd),
        Syntax::FloatSub => LoweredBinarySyntax::Binary(BinaryOp::FloatSub),
        Syntax::FloatMul => LoweredBinarySyntax::Binary(BinaryOp::FloatMul),
        Syntax::FloatDiv => LoweredBinarySyntax::Binary(BinaryOp::FloatDiv),
        Syntax::FloatRem => LoweredBinarySyntax::Binary(BinaryOp::FloatRem),
        Syntax::AddWrap => LoweredBinarySyntax::Binary(BinaryOp::AddWrap),
        Syntax::SubWrap => LoweredBinarySyntax::Binary(BinaryOp::SubWrap),
        Syntax::MulWrap => LoweredBinarySyntax::Binary(BinaryOp::MulWrap),
        Syntax::AddSat => LoweredBinarySyntax::Binary(BinaryOp::AddSat),
        Syntax::SubSat => LoweredBinarySyntax::Binary(BinaryOp::SubSat),
        Syntax::MulSat => LoweredBinarySyntax::Binary(BinaryOp::MulSat),
        Syntax::BitAnd => LoweredBinarySyntax::Binary(BinaryOp::BitAnd),
        Syntax::BitOr => LoweredBinarySyntax::Binary(BinaryOp::BitOr),
        Syntax::BitXor => LoweredBinarySyntax::Binary(BinaryOp::BitXor),
        Syntax::BitShl => LoweredBinarySyntax::Binary(BinaryOp::BitShl),
        Syntax::BitShr => LoweredBinarySyntax::Binary(BinaryOp::BitShr),
        Syntax::BitRotL => LoweredBinarySyntax::Binary(BinaryOp::BitRotL),
        Syntax::BitRotR => LoweredBinarySyntax::Binary(BinaryOp::BitRotR),
    }
}
