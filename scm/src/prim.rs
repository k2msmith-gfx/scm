//! Enough primitives to exercise the machine. Not the standard library --
//! that is S5, behind `syntax-rules` and the library system.
//!
//! The arithmetic carries two settled decisions (plan §4.5), and both are
//! about refusing to lose information quietly:
//!
//!   * **Fixnum overflow is an error**, not a silent widening to a flonum.
//!   * **`(/ 8 3)` is inexact**, because `ratios` is not claimed -- which is
//!     the Steel trap avoided by construction rather than by discipline.

use crate::bigint::BigInt;
use crate::heap::{Engine, ErrorKind, NumTag, NumVec, Obj, PortKind};
use crate::value::Value;
use crate::vm::{Vm, VmError};
use std::cmp::Ordering;
use std::rc::Rc;

use crate::value::{ObjRef, SymId};
use crate::writer::{Labels, display_str, write_str, write_with};

mod linalg;

type PResult = Result<Value, VmError>;

fn err(msg: impl Into<String>) -> VmError {
    VmError::Error(msg.into())
}

/// `n` copies of `fill`, **refusing rather than aborting** on a hostile
/// length.
///
/// `vec![fill; n]` does not panic on a length it cannot allocate -- it
/// **aborts the process**, because an allocation failure is not an unwinding
/// panic and so `catch_unwind` cannot contain it. That made
/// `(make-vector 9223372036854775807)` a way for a script to kill its host,
/// which is exactly what requirement 8 forbids: found by S7's aimed hostile
/// programs, where the token-soup fuzzer would never have reached it.
///
/// `try_reserve_exact` asks first and hands back an error, so the refusal is
/// an ordinary Scheme error that `guard` can catch.
fn filled<T: Clone>(who: &str, n: i64, fill: T) -> Result<Vec<T>, VmError> {
    if n < 0 {
        return Err(err(format!("{who}: negative length")));
    }
    let n = n as usize;
    let mut out: Vec<T> = Vec::new();
    out.try_reserve_exact(n)
        .map_err(|_| err(format!("{who}: cannot allocate {n} elements")))?;
    out.resize(n, fill);
    Ok(out)
}

/// A number as an `f64`, for when any argument is inexact.
///
/// Takes the engine because a bignum lives in the heap. Every caller had
/// to be threaded through for that, which is the point: `want_number`
/// accepts bignums now, so a path that still read `Value::Fixnum` and
/// `Value::Flonum` only would have met one and said "not a number" --
/// or worse, hit an `.expect("checked")`.
fn as_f64(e: &Engine, v: Value) -> Option<f64> {
    match v {
        Value::Fixnum(n) => Some(n as f64),
        Value::Flonum(x) => Some(x),
        Value::Obj(r) => match e.obj(r) {
            Obj::Bignum(b) => Some(b.to_f64()),
            _ => None,
        },
        _ => None,
    }
}

/// The exact integer behind a value, however it is stored. `None` for a
/// flonum or a non-number.
fn as_exact(e: &Engine, v: Value) -> Option<BigInt> {
    match v {
        Value::Fixnum(n) => Some(BigInt::from_i64(n)),
        Value::Obj(r) => match e.obj(r) {
            Obj::Bignum(b) => Some(b.clone()),
            _ => None,
        },
        _ => None,
    }
}

/// The ceiling on an exact integer, in bits. Unbounded means "not bounded
/// by the word size", not "allowed to exhaust the host": requirement 8
/// says a script must not be able to kill its process, and S7 found four
/// ways it could. `(expt 2 (expt 2 40))` is one more, so there is a limit
/// and it reports rather than allocating until the OOM killer arrives.
///
/// 2^20 bits is about 315,000 decimal digits -- past anything a scene or a
/// hash will want, and small enough that the quadratic multiply stays
/// answerable.
const MAX_EXACT_BITS: u64 = 1 << 20;

fn too_big(who: &str) -> VmError {
    err(format!(
        "{who}: exact integer too large (over {MAX_EXACT_BITS} bits)"
    ))
}

/// **One integer, one representation.** Every exact-integer result goes
/// through here: a value that fits comes back a `Fixnum`, and only what
/// does not becomes a heap bignum. Skipping this would let `5` exist as
/// both, and then `eqv?`, `equal-hash` and every `match` on `Value`
/// disagree with themselves.
///
/// It is also the one chokepoint for `MAX_EXACT_BITS`, so an operation
/// that grows without bound is caught wherever it happens rather than at
/// each site that might.
fn norm(e: &mut Engine, who: &str, b: BigInt) -> PResult {
    if b.to_i64().is_none() && b.bit_len() > MAX_EXACT_BITS {
        return Err(too_big(who));
    }
    Ok(e.exact_integer(b))
}

/// Fold the exact-integer arguments with `bx`, mirroring the fixnum path's
/// treatment of zero and one argument exactly.
fn exact_fold(
    who: &'static str,
    e: &mut Engine,
    args: &[Value],
    ident: i64,
    bx: fn(&BigInt, &BigInt) -> BigInt,
) -> PResult {
    let mut acc = match args.len() {
        0 => return Ok(Value::Fixnum(ident)),
        _ => BigInt::from_i64(ident),
    };
    let (first, rest) = if args.len() == 1 {
        (None, args)
    } else {
        (Some(args[0]), &args[1..])
    };
    if let Some(f) = first {
        acc = as_exact(e, f).expect("exact");
    }
    for &a in rest {
        let x = as_exact(e, a).expect("exact");
        acc = bx(&acc, &x);
        if acc.bit_len() > MAX_EXACT_BITS {
            return Err(too_big(who));
        }
    }
    norm(e, who, acc)
}

fn is_exact_int(e: &Engine, v: Value) -> bool {
    matches!(v, Value::Fixnum(_))
        || matches!(v, Value::Obj(r) if matches!(e.obj(r), Obj::Bignum(_)))
}

/// Checked on every argument of every arithmetic operation, so the common
/// case is kept to two tag tests that never touch the heap. Going through
/// `as_f64` would be shorter and would make a bignum's heap read part of
/// the fixnum path -- measured at about 3% on a fixnum-heavy loop, which
/// is the whole budget S18 had.
fn want_number(who: &str, v: Value, e: &Engine) -> Result<(), VmError> {
    if matches!(v, Value::Fixnum(_) | Value::Flonum(_)) {
        return Ok(());
    }
    if is_exact_int(e, v) {
        return Ok(());
    }
    Err(err(format!("{who}: not a number: {}", write_str(e, v))))
}

/// Fixnums only -- the fast path's precondition. A bignum argument is
/// exact but not a fixnum, so it takes the slower exact path.
fn all_fixnum(args: &[Value]) -> bool {
    args.iter().all(|v| matches!(v, Value::Fixnum(_)))
}

fn all_exact_int(e: &Engine, args: &[Value]) -> bool {
    args.iter().all(|&v| is_exact_int(e, v))
}

/// `+`, `-` and `*` stay exact on exact inputs, and **overflow widens**
/// rather than raising: `exact-closed` is claimed now (plan §2.3,
/// [numeric-tower.md](../../docs/numeric-tower.md)).
///
/// The fixnum path is unchanged and still first, which is the point. Every
/// scene-sized calculation stays three `i64` operations and an allocation-free
/// return; the bignum path is reached only when `checked_*` says the
/// answer does not fit, and then the *whole* fold is redone exactly rather
/// than being resumed, because `acc` has already lost the information.
fn arith(
    who: &'static str,
    e: &mut Engine,
    args: &[Value],
    ident: i64,
    fx: fn(i64, i64) -> Option<i64>,
    bx: fn(&BigInt, &BigInt) -> BigInt,
    fl: fn(f64, f64) -> f64,
) -> PResult {
    for &a in args {
        want_number(who, a, e)?;
    }
    if all_fixnum(args) {
        let mut acc = match args.len() {
            0 => return Ok(Value::Fixnum(ident)),
            1 => ident,
            _ => match args[0] {
                Value::Fixnum(n) => n,
                _ => unreachable!("all_fixnum"),
            },
        };
        let rest = if args.len() == 1 { args } else { &args[1..] };
        let mut overflowed = false;
        for &a in rest {
            let Value::Fixnum(n) = a else {
                unreachable!("all_fixnum")
            };
            match fx(acc, n) {
                Some(next) => acc = next,
                None => {
                    overflowed = true;
                    break;
                }
            }
        }
        if !overflowed {
            return Ok(Value::Fixnum(acc));
        }
        return exact_fold(who, e, args, ident, bx);
    }
    if all_exact_int(e, args) {
        return exact_fold(who, e, args, ident, bx);
    }
    let mut acc = match args.len() {
        0 => return Ok(Value::Fixnum(ident)),
        1 => ident as f64,
        _ => as_f64(e, args[0]).expect("checked"),
    };
    let rest = if args.len() == 1 { args } else { &args[1..] };
    for &a in rest {
        acc = fl(acc, as_f64(e, a).expect("checked"));
    }
    Ok(Value::Flonum(acc))
}

fn add(e: &mut Engine, a: &[Value]) -> PResult {
    // `(+ x)` is `x`, not `0 + x`: for a flonum the two differ in the sign
    // of zero, and `(+ -0.0)` must stay `-0.0`.
    if let [Value::Flonum(x)] = a {
        return Ok(Value::Flonum(*x));
    }
    arith("+", e, a, 0, i64::checked_add, BigInt::add, |x, y| x + y)
}
fn sub(e: &mut Engine, a: &[Value]) -> PResult {
    if a.is_empty() {
        return Err(err("-: needs at least one argument"));
    }
    // `(- x)` is NEGATION, not `0 - x`: IEEE `0.0 - 0.0` is `+0.0`, so the
    // fold with identity 0 answered `(- 0.0)` => `0.0` where R7RS and IEEE
    // want `-0.0` (and `(/ 1 (- 0.0))` => `-inf.0`). Exact `(- 0)` is
    // still the fold's `0`: an exact zero has no sign.
    if let [Value::Flonum(x)] = a {
        return Ok(Value::Flonum(-*x));
    }
    arith("-", e, a, 0, i64::checked_sub, BigInt::sub, |x, y| x - y)
}
fn mul(e: &mut Engine, a: &[Value]) -> PResult {
    arith("*", e, a, 1, i64::checked_mul, BigInt::mul, |x, y| x * y)
}

/// Division is where the absence of `ratios` shows. `(/ 8 4)` is the exact 2;
/// `(/ 8 3)` is the inexact 2.666… rather than the rational 8/3, which is what
/// silently turned Steel's `lorenz` into bignum arithmetic.
fn div(e: &mut Engine, a: &[Value]) -> PResult {
    if a.is_empty() {
        return Err(err("/: needs at least one argument"));
    }
    for &x in a {
        want_number("/", x, e)?;
    }
    let (first, rest) = if a.len() == 1 {
        (Value::Fixnum(1), a)
    } else {
        (a[0], &a[1..])
    };
    if all_fixnum(a) {
        let Value::Fixnum(mut acc) = first else {
            unreachable!()
        };
        let mut exact = true;
        let mut facc = acc as f64;
        for &d in rest {
            let Value::Fixnum(d) = d else { unreachable!() };
            if d == 0 {
                return Err(err("/: division by exact zero"));
            }
            if exact && acc % d == 0 {
                acc /= d;
                facc = acc as f64;
            } else {
                if exact {
                    facc = acc as f64;
                    exact = false;
                }
                facc /= d as f64;
            }
        }
        return Ok(if exact {
            Value::Fixnum(acc)
        } else {
            Value::Flonum(facc)
        });
    }

    // The same shape exactly, over bignums. `(/ 2^64 2)` is the exact
    // 2^63; `(/ 2^64 3)` is inexact, because `ratios` is still not
    // claimed and that is a decision, not an omission
    // ([numeric-tower.md](../../docs/numeric-tower.md) §5).
    if all_exact_int(e, a) {
        let mut acc = as_exact(e, first).expect("exact");
        let mut exact = true;
        let mut facc = acc.to_f64();
        for &dv in rest {
            let d = as_exact(e, dv).expect("exact");
            if d.is_zero() {
                return Err(err("/: division by exact zero"));
            }
            if exact {
                let (q, r) = acc.divrem(&d).expect("non-zero divisor");
                if r.is_zero() {
                    acc = q;
                    facc = acc.to_f64();
                    continue;
                }
                // Inexact from here on, starting with this division.
                facc = acc.to_f64();
                exact = false;
            }
            facc /= d.to_f64();
        }
        return if exact {
            norm(e, "/", acc)
        } else {
            Ok(Value::Flonum(facc))
        };
    }
    let mut acc = as_f64(e, first).expect("checked");
    for &d in rest {
        acc /= as_f64(e, d).expect("checked");
    }
    Ok(Value::Flonum(acc))
}

/// Compare an exact integer with a flonum **exactly**, by splitting the
/// flonum at its integral part. Going through `as_f64` on both sides would
/// round the exact one, and past 2^53 that turns distinct integers into
/// equal doubles -- the mistake `=` already guarded against for fixnums
/// with `i128`, which a bignum makes unguardable that way.
fn cmp_exact_flonum(e: &Engine, exact: Value, f: f64) -> Option<Ordering> {
    if f.is_nan() {
        return None;
    }
    if f == f64::INFINITY {
        return Some(Ordering::Less);
    }
    if f == f64::NEG_INFINITY {
        return Some(Ordering::Greater);
    }
    let x = as_exact(e, exact)?;
    let t = f.trunc();
    let whole = BigInt::from_f64(t)?;
    match x.cmp(&whole) {
        // Equal to the integral part, so the fraction decides.
        Ordering::Equal => {
            if f > t {
                Some(Ordering::Less)
            } else if f < t {
                Some(Ordering::Greater)
            } else {
                Some(Ordering::Equal)
            }
        }
        other => Some(other),
    }
}

/// The ordering of two numbers, or `None` when a NaN is involved and every
/// comparison is false.
fn num_cmp(e: &Engine, a: Value, b: Value) -> Option<Ordering> {
    // The overwhelmingly common case, kept first and allocation-free.
    if let (Value::Fixnum(x), Value::Fixnum(y)) = (a, b) {
        return Some(x.cmp(&y));
    }
    let (a_exact, b_exact) = (is_exact_int(e, a), is_exact_int(e, b));
    if a_exact && b_exact {
        return Some(as_exact(e, a)?.cmp(&as_exact(e, b)?));
    }
    if a_exact {
        return cmp_exact_flonum(e, a, as_f64(e, b)?);
    }
    if b_exact {
        return cmp_exact_flonum(e, b, as_f64(e, a)?).map(Ordering::reverse);
    }
    as_f64(e, a)?.partial_cmp(&as_f64(e, b)?)
}

fn compare(
    who: &'static str,
    e: &Engine,
    args: &[Value],
    ok: fn(Ordering) -> bool,
) -> PResult {
    if args.len() < 2 {
        return Err(err(format!("{who}: needs at least two arguments")));
    }
    for &a in args {
        want_number(who, a, e)?;
    }
    // All-fixnum first, which is nearly every comparison a program makes:
    // no `Option`, no engine, no conversion.
    if all_fixnum(args) {
        for w in args.windows(2) {
            let (Value::Fixnum(x), Value::Fixnum(y)) = (w[0], w[1]) else {
                unreachable!("all_fixnum")
            };
            if !ok(x.cmp(&y)) {
                return Ok(Value::Bool(false));
            }
        }
        return Ok(Value::Bool(true));
    }
    for w in args.windows(2) {
        match num_cmp(e, w[0], w[1]) {
            Some(o) if ok(o) => {}
            // `None` is a NaN, and every comparison against one is false.
            _ => return Ok(Value::Bool(false)),
        }
    }
    Ok(Value::Bool(true))
}

/// `=` on a mixed pair must be mathematically correct, which comparing two
/// f64s is not: 9007199254740993 is not representable, so converting it
/// makes it equal to 9007199254740992.0. `num_cmp` is where that care
/// lives now, because a bignum cannot be checked in `i128` either.
fn num_eq(e: &mut Engine, a: &[Value]) -> PResult {
    compare("=", e, a, |o| o == Ordering::Equal)
}
fn lt(e: &mut Engine, a: &[Value]) -> PResult {
    compare("<", e, a, |o| o == Ordering::Less)
}
fn gt(e: &mut Engine, a: &[Value]) -> PResult {
    compare(">", e, a, |o| o == Ordering::Greater)
}
fn le(e: &mut Engine, a: &[Value]) -> PResult {
    compare("<=", e, a, |o| o != Ordering::Greater)
}
fn ge(e: &mut Engine, a: &[Value]) -> PResult {
    compare(">=", e, a, |o| o != Ordering::Less)
}

fn one(who: &str, a: &[Value]) -> Result<Value, VmError> {
    match a {
        [v] => Ok(*v),
        _ => Err(err(format!("{who}: expects one argument, got {}", a.len()))),
    }
}

fn cons(e: &mut Engine, a: &[Value]) -> PResult {
    match a {
        [car, cdr] => Ok(e.cons(*car, *cdr)),
        _ => Err(err("cons: expects two arguments")),
    }
}

fn car(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("car", a)?;
    match v {
        Value::Obj(r) => match e.obj(r) {
            Obj::Pair(car, _) => Ok(*car),
            _ => Err(err(format!("car: not a pair: {}", write_str(e, v)))),
        },
        _ => Err(err(format!("car: not a pair: {}", write_str(e, v)))),
    }
}

fn cdr(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("cdr", a)?;
    match v {
        Value::Obj(r) => match e.obj(r) {
            Obj::Pair(_, cdr) => Ok(*cdr),
            _ => Err(err(format!("cdr: not a pair: {}", write_str(e, v)))),
        },
        _ => Err(err(format!("cdr: not a pair: {}", write_str(e, v)))),
    }
}

fn is_null(_e: &mut Engine, a: &[Value]) -> PResult {
    Ok(Value::Bool(matches!(one("null?", a)?, Value::Null)))
}

fn is_pair(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("pair?", a)?;
    Ok(Value::Bool(matches!(
        v,
        Value::Obj(r) if matches!(e.obj(r), Obj::Pair(..))
    )))
}

fn not(_e: &mut Engine, a: &[Value]) -> PResult {
    Ok(Value::Bool(!one("not", a)?.is_truthy()))
}

fn is_zero(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("zero?", a)?;
    want_number("zero?", v, e)?;
    Ok(Value::Bool(as_f64(e, v) == Some(0.0)))
}

/// `eq?` is identity. Immediates compare by value, and heap objects by
/// `ObjRef`, which `Value`'s own `PartialEq` already does -- interning is what
/// makes two `:aces` the same object, and so usable as an enum value.
fn eq(_e: &mut Engine, a: &[Value]) -> PResult {
    match a {
        [x, y] => Ok(Value::Bool(x == y)),
        _ => Err(err("eq?: expects two arguments")),
    }
}

/// `eqv?`. For the immediates this is `eq?`, since they compare by value.
///
/// **A bignum is the exception**, and it is not optional: a bignum is a
/// number that happens to live in the heap, so two references holding the
/// same integer are `eqv?` -- R7RS requires `eqv?` to be true of two exact
/// numbers that are `=`. Comparing the `Value`s alone would compare heap
/// addresses and report `#f` while `equal?` reported `#t`, which is the
/// kind of disagreement normalisation exists to prevent.
fn eqv(e: &mut Engine, a: &[Value]) -> PResult {
    match a {
        [x, y] => Ok(Value::Bool(eqv_values(e, *x, *y))),
        _ => Err(err("eqv?: expects two arguments")),
    }
}

fn eqv_values(e: &Engine, x: Value, y: Value) -> bool {
    if x == y {
        return true;
    }
    match (x, y) {
        (Value::Obj(r1), Value::Obj(r2)) => {
            matches!((e.obj(r1), e.obj(r2)), (Obj::Bignum(a), Obj::Bignum(b)) if a == b)
        }
        _ => false,
    }
}

fn equal(e: &mut Engine, a: &[Value]) -> PResult {
    match a {
        [x, y] => Ok(Value::Bool(e.equal(*x, *y))),
        _ => Err(err("equal?: expects two arguments")),
    }
}

fn list(e: &mut Engine, a: &[Value]) -> PResult {
    Ok(e.list(a))
}

/// `length`, which must **answer** on a circular list rather than spin.
///
/// This is a Rust primitive, so its loop contains no safepoint -- which makes
/// a cycle here worse than a cycle in Scheme: not stoppable by fuel, not by
/// the interrupt, not by a timeout. A script could hang its host with no way
/// back, which is requirement 8 broken outright. Found by S7's aimed hostile
/// programs; `list?` had the same hole and the same fix.
fn length(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("length", a)?;
    let mut n = 0i64;
    let mut slow = v;
    let mut fast = v;
    loop {
        // `fast` moves two cells per one of `slow`; if they meet, it is a
        // cycle.
        match step(e, fast) {
            Step::End => return Ok(Value::Fixnum(n)),
            Step::Improper => return Err(err("length: not a proper list")),
            Step::Next(f1) => {
                n += 1;
                match step(e, f1) {
                    Step::End => return Ok(Value::Fixnum(n)),
                    Step::Improper => return Err(err("length: not a proper list")),
                    Step::Next(f2) => {
                        n += 1;
                        fast = f2;
                        slow = match step(e, slow) {
                            Step::Next(s) => s,
                            _ => return Err(err("length: not a proper list")),
                        };
                        if slow == fast {
                            return Err(err("length: circular list"));
                        }
                    }
                }
            }
        }
    }
}

/// One cdr step, for the cycle-safe walks.
enum Step {
    Next(Value),
    End,
    Improper,
}

fn step(e: &Engine, v: Value) -> Step {
    match v {
        Value::Null => Step::End,
        Value::Obj(r) => match e.obj(r) {
            Obj::Pair(_, cdr) => Step::Next(*cdr),
            _ => Step::Improper,
        },
        _ => Step::Improper,
    }
}

fn vector(e: &mut Engine, a: &[Value]) -> PResult {
    // `(vector …)` and `[…]` build the same thing. The flag records that
    // the elements were evaluated, which is true of whatever a constructor
    // makes; it no longer affects how the value prints (plan §4.9).
    Ok(e.vector(a.to_vec(), true))
}

fn vector_ref(e: &mut Engine, a: &[Value]) -> PResult {
    match a {
        [v @ Value::Obj(r), Value::Fixnum(i)] => match e.obj(*r) {
            Obj::Vector { items, .. } => items
                .get(*i as usize)
                .copied()
                .ok_or_else(|| err(format!("vector-ref: index {i} out of range"))),
            _ => Err(err(format!(
                "vector-ref: not a vector: {}",
                write_str(e, *v)
            ))),
        },
        _ => Err(err("vector-ref: expects a vector and an exact index")),
    }
}

fn vector_length(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("vector-length", a)?;
    match v {
        Value::Obj(r) => match e.obj(r) {
            Obj::Vector { items, .. } => Ok(Value::Fixnum(items.len() as i64)),
            _ => Err(err(format!(
                "vector-length: not a vector: {}",
                write_str(e, v)
            ))),
        },
        _ => Err(err(format!(
            "vector-length: not a vector: {}",
            write_str(e, v)
        ))),
    }
}

fn is_keyword(_e: &mut Engine, a: &[Value]) -> PResult {
    Ok(Value::Bool(matches!(
        one("keyword?", a)?,
        Value::Keyword(_)
    )))
}

fn is_symbol(_e: &mut Engine, a: &[Value]) -> PResult {
    Ok(Value::Bool(matches!(one("symbol?", a)?, Value::Symbol(_))))
}

/// `(values obj …)`. One value is not wrapped: `(values x)` IS `x`, so a
/// procedure that returns normally and one that returns a single value are
/// indistinguishable, which is what R7RS requires.
fn values_prim(e: &mut Engine, a: &[Value]) -> PResult {
    match a {
        [v] => Ok(*v),
        _ => Ok(e.alloc(Obj::Values(a.to_vec()))),
    }
}

#[allow(dead_code)]
/// A placeholder: `apply` is recognised by the VM before a primitive is ever
/// called, because a primitive cannot reach the control stack to call
/// anything. This body exists so the name has a slot in the table.
fn apply_placeholder(_e: &mut Engine, _a: &[Value]) -> PResult {
    Err(err("apply: internal error (should be handled by the VM)"))
}

/// The R7RS numeric tower, minus the parts §2.3 does not claim.
macro_rules! float_prim {
    ($name:ident, $f:expr) => {
        fn $name(e: &mut Engine, a: &[Value]) -> PResult {
            let v = one(stringify!($name), a)?;
            want_number(stringify!($name), v, e)?;
            let x: f64 = as_f64(e, v).expect("checked");
            Ok(Value::Flonum($f(x)))
        }
    };
}

float_prim!(p_sin, f64::sin);
float_prim!(p_cos, f64::cos);
float_prim!(p_tan, f64::tan);
float_prim!(p_asin, f64::asin);
float_prim!(p_acos, f64::acos);
float_prim!(p_exp, f64::exp);

/// `sqrt` of an exact perfect square is exact, which R7RS asks for and which
/// keeps `(sqrt 4)` from becoming inexact in a scene.
fn p_sqrt(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("sqrt", a)?;
    want_number("sqrt", v, e)?;
    if let Value::Fixnum(n) = v
        && n >= 0
    {
        let r = (n as f64).sqrt().round() as i64;
        if r * r == n {
            return Ok(Value::Fixnum(r));
        }
    }
    Ok(Value::Flonum(as_f64(e, v).expect("checked").sqrt()))
}

/// One argument is the natural log; two is a log in the given base.
fn p_log(e: &mut Engine, a: &[Value]) -> PResult {
    for &x in a {
        want_number("log", x, e)?;
    }
    match a {
        [x] => Ok(Value::Flonum(as_f64(e, *x).expect("checked").ln())),
        [x, b] => Ok(Value::Flonum(
            as_f64(e, *x).expect("checked").ln() / as_f64(e, *b).expect("checked").ln(),
        )),
        _ => Err(err("log: expects one or two arguments")),
    }
}

/// R7RS's two-argument `atan` *is* Janet's `math/atan2`, which is one less
/// thing for a conversion to get wrong.
fn p_atan(e: &mut Engine, a: &[Value]) -> PResult {
    for &x in a {
        want_number("atan", x, e)?;
    }
    match a {
        [x] => Ok(Value::Flonum(as_f64(e, *x).expect("checked").atan())),
        [y, x] => Ok(Value::Flonum(
            as_f64(e, *y).expect("checked").atan2(as_f64(e, *x).expect("checked")),
        )),
        _ => Err(err("atan: expects one or two arguments")),
    }
}

/// `expt`, exact when it can be.
fn p_expt(e: &mut Engine, a: &[Value]) -> PResult {
    match a {
        [base, exp] => {
            want_number("expt", *base, e)?;
            want_number("expt", *exp, e)?;
            // The fixnum fast path, unchanged: a small exponent that
            // cannot overflow stays three multiplies and no allocation.
            if let (Value::Fixnum(b), Value::Fixnum(x)) = (base, exp)
                && *x >= 0
                && *x < 63
            {
                let mut acc: i64 = 1;
                let mut fits = true;
                for _ in 0..*x {
                    match acc.checked_mul(*b) {
                        Some(next) => acc = next,
                        None => {
                            fits = false;
                            break;
                        }
                    }
                }
                if fits {
                    return Ok(Value::Fixnum(acc));
                }
            }
            // An exact base raised to a non-negative exact integer power is
            // exact, however big it gets. The size is **checked before the
            // work**, because `(expt 2 (expt 2 40))` must report rather
            // than allocate until the process dies: the result has
            // `bit_len(base) * exp` bits and that is knowable up front.
            if is_exact_int(e, *base)
                && let Some(x) = as_exact(e, *exp)
                && !x.is_negative()
            {
                let b = as_exact(e, *base).expect("exact");
                let Some(x_small) = x.to_i64() else {
                    return Err(too_big("expt"));
                };
                if b.is_zero() {
                    return Ok(Value::Fixnum(if x_small == 0 { 1 } else { 0 }));
                }
                let bits = b.bit_len().saturating_mul(x_small.max(0) as u64);
                if bits > MAX_EXACT_BITS || x_small > u32::MAX as i64 {
                    return Err(too_big("expt"));
                }
                return norm(e, "expt", b.pow(x_small as u32));
            }
            Ok(Value::Flonum(
                as_f64(e, *base).expect("checked").powf(as_f64(e, *exp).expect("checked")),
            ))
        }
        _ => Err(err("expt: expects two arguments")),
    }
}

/// `floor`, `ceiling`, `round` and `truncate` keep exactness on an exact
/// argument, as R7RS requires.
macro_rules! round_prim {
    ($name:ident, $who:expr, $f:expr) => {
        fn $name(e: &mut Engine, a: &[Value]) -> PResult {
            let v = one($who, a)?;
            want_number($who, v, e)?;
            match v {
                // An exact integer is already rounded, whichever way it is
                // stored, so these are the identity on it.
                _ if is_exact_int(e, v) => Ok(v),
                _ => Ok(Value::Flonum($f(as_f64(e, v).expect("checked")))),
            }
        }
    };
}

round_prim!(p_floor, "floor", f64::floor);
round_prim!(p_ceiling, "ceiling", f64::ceil);
round_prim!(p_truncate, "truncate", f64::trunc);
// R7RS `round` rounds to even, which `f64::round` does not.
round_prim!(p_round, "round", |x: f64| {
    let r = x.round();
    if (x - x.trunc()).abs() == 0.5 && r % 2.0 != 0.0 {
        r - x.signum()
    } else {
        r
    }
});

fn p_abs(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("abs", a)?;
    want_number("abs", v, e)?;
    match v {
        // `(abs i64::MIN)` has no fixnum, and now has an answer.
        Value::Fixnum(n) => match n.checked_abs() {
            Some(m) => Ok(Value::Fixnum(m)),
            None => norm(e, "abs", BigInt::from_i64(n).abs()),
        },
        _ if is_exact_int(e, v) => {
            let b = as_exact(e, v).expect("exact");
            norm(e, "abs", b.abs())
        }
        _ => Ok(Value::Flonum(as_f64(e, v).expect("checked").abs())),
    }
}

/// An integer argument, exact **or inexact**.
///
/// R7RS's `quotient`, `remainder`, `modulo`, `gcd`, `lcm`, `floor/` and
/// `truncate/` are about *integers*, and `32.0` is an integer. Refusing a
/// flonum outright was the wrong reading: the exactness of the arguments
/// decides the exactness of the **result**, not whether the call is legal.
/// `(remainder -13 -4.0)` is `-1.0`.
fn int_arg(who: &str, e: &Engine, v: Value) -> Result<(i64, bool), VmError> {
    match v {
        Value::Fixnum(n) => Ok((n, false)),
        // The magnitude check is what keeps `as i64` from being a saturating
        // lie: an f64 above 2^63 has no i64 to become.
        Value::Flonum(x) if x.fract() == 0.0 && x.abs() < 9.223372036854776e18 => {
            Ok((x as i64, true))
        }
        _ => Err(err(format!(
            "{who}: expects integers, got {}",
            write_str(e, v)
        ))),
    }
}

/// An integral result, inexact if any argument was.
fn int_result(n: i64, inexact: bool) -> Value {
    if inexact {
        Value::Flonum(n as f64)
    } else {
        Value::Fixnum(n)
    }
}

fn int_pair(who: &'static str, e: &Engine, a: &[Value]) -> Result<(i64, i64, bool), VmError> {
    match a {
        [x, y] => {
            let (x, xi) = int_arg(who, e, *x)?;
            let (y, yi) = int_arg(who, e, *y)?;
            if y == 0 {
                return Err(err(format!("{who}: division by zero")));
            }
            Ok((x, y, xi || yi))
        }
        _ => Err(err(format!("{who}: expects two integers"))),
    }
}

/// The division family when either side is a bignum. `None` when both are
/// fixnums, so the fixnum path below runs unchanged and unslowed.
fn big_pair(
    who: &str,
    e: &Engine,
    a: &[Value],
) -> Result<Option<(BigInt, BigInt)>, VmError> {
    let [x, y] = a else {
        return Err(err(format!("{who}: expects two integers")));
    };
    if matches!(x, Value::Fixnum(_)) && matches!(y, Value::Fixnum(_)) {
        return Ok(None);
    }
    if !(is_exact_int(e, *x) && is_exact_int(e, *y)) {
        return Ok(None);
    }
    let bx = as_exact(e, *x).expect("exact");
    let by = as_exact(e, *y).expect("exact");
    if by.is_zero() {
        return Err(err(format!("{who}: division by zero")));
    }
    Ok(Some((bx, by)))
}

fn p_quotient(e: &mut Engine, a: &[Value]) -> PResult {
    if let Some((x, y)) = big_pair("quotient", e, a)? {
        let (q, _) = x.divrem(&y).expect("non-zero divisor");
        return norm(e, "quotient", q);
    }
    let (x, y, inexact) = int_pair("quotient", e, a)?;
    Ok(int_result(x.wrapping_div(y), inexact))
}

/// `i64::MIN % -1` **overflows** -- the quotient is not representable, so the
/// hardware traps and Rust panics in a debug build. Found by S7's aimed
/// hostile programs. The mathematical answer is 0, and `checked_rem` is how
/// to say that without a special case for the one input.
fn p_remainder(e: &mut Engine, a: &[Value]) -> PResult {
    if let Some((x, y)) = big_pair("remainder", e, a)? {
        let (_, r) = x.divrem(&y).expect("non-zero divisor");
        return norm(e, "remainder", r);
    }
    let (x, y, inexact) = int_pair("remainder", e, a)?;
    Ok(int_result(x.checked_rem(y).unwrap_or(0), inexact))
}

/// `modulo` takes the sign of the *divisor*, which the first version got
/// wrong for a negative one -- `(modulo 13 -4)` is -3, not -1. Found by the
/// R7RS suite; `rem_euclid` is not this operation.
fn p_modulo(e: &mut Engine, a: &[Value]) -> PResult {
    if let Some((x, y)) = big_pair("modulo", e, a)? {
        // The sign of the *divisor*, as for fixnums: `divrem`'s remainder
        // takes the dividend's sign, so correct it when they differ.
        let (_, r) = x.divrem(&y).expect("non-zero divisor");
        let m = if !r.is_zero() && r.is_negative() != y.is_negative() {
            r.add(&y)
        } else {
            r
        };
        return norm(e, "modulo", m);
    }
    let (x, y, inexact) = int_pair("modulo", e, a)?;
    // Every step here can overflow on the i64 edges: the remainder itself
    // for `i64::MIN % -1`, and the `+ y` for a large remainder. Wrapping is
    // correct for the sign correction because the true result is always
    // within range even when the intermediate is not.
    let r = x.checked_rem(y).unwrap_or(0);
    Ok(int_result(
        r.wrapping_add(y).checked_rem(y).unwrap_or(0),
        inexact,
    ))
}

fn p_min(e: &mut Engine, a: &[Value]) -> PResult {
    fold_extreme("min", e, a, true)
}

fn p_max(e: &mut Engine, a: &[Value]) -> PResult {
    fold_extreme("max", e, a, false)
}

/// R7RS: if any argument is inexact, the result is inexact.
fn fold_extreme(who: &'static str, e: &Engine, a: &[Value], want_min: bool) -> PResult {
    if a.is_empty() {
        return Err(err(format!("{who}: needs at least one argument")));
    }
    for &x in a {
        want_number(who, x, e)?;
    }
    let inexact = a.iter().any(|v| matches!(v, Value::Flonum(_)));
    let mut best = a[0];
    for &x in &a[1..] {
        let (bx, xx) = (as_f64(e, best).expect("checked"), as_f64(e, x).expect("checked"));
        if (want_min && xx < bx) || (!want_min && xx > bx) {
            best = x;
        }
    }
    Ok(if inexact {
        Value::Flonum(as_f64(e, best).expect("checked"))
    } else {
        best
    })
}

fn p_exact_to_inexact(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("exact->inexact", a)?;
    want_number("exact->inexact", v, e)?;
    Ok(Value::Flonum(as_f64(e, v).expect("checked")))
}

fn p_is_exact(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("exact?", a)?;
    want_number("exact?", v, e)?;
    // A bignum is exact: it is an exact integer that happens not to fit a
    // fixnum, which is a storage fact and not a numeric one.
    Ok(Value::Bool(is_exact_int(e, v)))
}

fn p_is_number(e: &mut Engine, a: &[Value]) -> PResult {
    Ok(Value::Bool(as_f64(e, one("number?", a)?).is_some()))
}

/// R7RS makes the port optional on every input primitive, defaulting to
/// `current-input-port`. The engine-level readers take it positionally, so
/// this fills position `at` from the parameter when the call left it out,
/// and otherwise passes the arguments through untouched -- an arity error
/// stays the primitive's own.
fn with_in_port(vm: &mut Vm, a: &[Value], at: usize, f: crate::vm::PrimFn) -> PResult {
    if let Some(&port) = a.get(at) {
        materialize_stdin(&mut vm.engine, port);
        return f(&mut vm.engine, a);
    }
    let port = param_now(vm, "current-input-port")?;
    materialize_stdin(&mut vm.engine, port);
    let mut args = a.to_vec();
    args.push(port);
    f(&mut vm.engine, &args)
}

/// A `PortKind::Stdin` becomes a string port over everything stdin had, the
/// first time something reads it. See the variant's note in `heap.rs`.
fn materialize_stdin(e: &mut Engine, port: Value) {
    let Value::Obj(r) = port else { return };
    if !matches!(e.obj(r), Obj::Port { kind: PortKind::Stdin, .. }) {
        return;
    }
    let mut text = String::new();
    let _ = std::io::Read::read_to_string(&mut std::io::stdin(), &mut text);
    if let Obj::Port { kind, .. } = e.obj_mut(r) {
        *kind = PortKind::StringIn { chars: text.chars().collect(), pos: 0 };
    }
}

/// The port to write to: the optional argument, or `current-output-port`.
fn out_port(vm: &Vm, a: &[Value], at: usize) -> Result<Value, VmError> {
    match a.get(at) {
        Some(v) => Ok(*v),
        None => param_now(vm, "current-output-port"),
    }
}

fn display(vm: &mut Vm, a: &[Value]) -> PResult {
    let v = match a.first() {
        Some(v) => *v,
        None => return Err(err("display: expects a value")),
    };
    let port = out_port(vm, a, 1)?;
    let text = display_str(&vm.engine, v);
    emit(&mut vm.engine, port, &text)?;
    Ok(Value::Unspecified)
}

fn write_prim(vm: &mut Vm, a: &[Value]) -> PResult {
    let v = match a.first() {
        Some(v) => *v,
        None => return Err(err("write: expects a value")),
    };
    let port = out_port(vm, a, 1)?;
    let text = write_str(&vm.engine, v);
    emit(&mut vm.engine, port, &text)?;
    Ok(Value::Unspecified)
}

fn newline(vm: &mut Vm, a: &[Value]) -> PResult {
    let port = out_port(vm, a, 0)?;
    emit(&mut vm.engine, port, "\n")?;
    Ok(Value::Unspecified)
}

fn write_char(vm: &mut Vm, a: &[Value]) -> PResult {
    let c = match a.first() {
        Some(Value::Char(c)) => *c,
        _ => return Err(err("write-char: expects a character")),
    };
    let port = out_port(vm, a, 1)?;
    emit(&mut vm.engine, port, &c.to_string())?;
    Ok(Value::Unspecified)
}

fn write_string(vm: &mut Vm, a: &[Value]) -> PResult {
    let v = match a.first() {
        Some(v) => *v,
        None => return Err(err("write-string: expects a string")),
    };
    str_chars("write-string", &vm.engine, v)?;
    let port = out_port(vm, a, 1)?;
    let cs = str_chars("write-string", &vm.engine, v)?;
    let (start, end) = range_of("write-string", a, 2, cs.len())?;
    let text: String = cs[start..end].iter().collect();
    emit(&mut vm.engine, port, &text)?;
    Ok(Value::Unspecified)
}

/// `write-simple` prints without labels, which R7RS says may not terminate
/// on a cycle -- and now that `set-cdr!` exists, can be made to prove it.
fn write_simple(vm: &mut Vm, a: &[Value]) -> PResult {
    let v = match a.first() {
        Some(v) => *v,
        None => return Err(err("write-simple: expects a value")),
    };
    let port = out_port(vm, a, 1)?;
    let text = write_with(&vm.engine, v, true, Labels::None);
    emit(&mut vm.engine, port, &text)?;
    Ok(Value::Unspecified)
}

/// `write-shared` labels every shared node, not only the cyclic ones.
fn write_shared(vm: &mut Vm, a: &[Value]) -> PResult {
    let v = match a.first() {
        Some(v) => *v,
        None => return Err(err("write-shared: expects a value")),
    };
    let port = out_port(vm, a, 1)?;
    let text = write_with(&vm.engine, v, true, Labels::Shared);
    emit(&mut vm.engine, port, &text)?;
    Ok(Value::Unspecified)
}

fn read_char_prim(e: &mut Engine, a: &[Value]) -> PResult {
    read_char(e, a, false)
}

fn peek_char_prim(e: &mut Engine, a: &[Value]) -> PResult {
    read_char(e, a, true)
}


// ── vectors ──────────────────────────────────────────────────────────────
//
// One vector type, and it grows. R7RS vectors are fixed-length and the
// standard has no growable sequence at all, but ray's scene corpus does
// `array/push` 248 times across 48 files (scene-language-survey §2), so the
// idiom has to exist. The survey floated a separate growable type with a
// wrapper; this is simpler and was the better answer once written down --
// `Obj::Vector` already holds a `Vec<Value>`, so `vector-push!` is one
// operation rather than a second type that every `vector?` has to know about.
//
// It is a documented non-standard addition, not the recommended idiom: a model
// writes accumulate-and-reverse (plan §4.9), and that path is the fast one.

fn vec_ref(who: &str, e: &Engine, v: Value) -> Result<crate::value::ObjRef, VmError> {
    match v {
        Value::Obj(r) if matches!(e.obj(r), Obj::Vector { .. }) => Ok(r),
        _ => Err(err(format!("{who}: not a vector: {}", write_str(e, v)))),
    }
}

fn make_vector(e: &mut Engine, a: &[Value]) -> PResult {
    let (n, fill) = match a {
        [Value::Fixnum(n)] => (*n, Value::Bool(false)),
        [Value::Fixnum(n), fill] => (*n, *fill),
        _ => return Err(err("make-vector: expects a length and an optional fill")),
    };
    Ok(e.vector(filled("make-vector", n, fill)?, true))
}

fn vector_set(e: &mut Engine, a: &[Value]) -> PResult {
    match a {
        [v, Value::Fixnum(i), x] => {
            let r = vec_ref("vector-set!", e, *v)?;
            let (i, x) = (*i, *x);
            let Obj::Vector { items, .. } = e.obj_mut(r) else {
                unreachable!("checked")
            };
            match items.get_mut(i as usize) {
                Some(slot) => {
                    *slot = x;
                    Ok(Value::Unspecified)
                }
                None => Err(err(format!("vector-set!: index {i} out of range"))),
            }
        }
        _ => Err(err("vector-set!: expects a vector, an index and a value")),
    }
}

/// The growable addition.
fn vector_push(e: &mut Engine, a: &[Value]) -> PResult {
    match a {
        [v, rest @ ..] => {
            let r = vec_ref("vector-push!", e, *v)?;
            let rest: Vec<Value> = rest.to_vec();
            let Obj::Vector { items, .. } = e.obj_mut(r) else {
                unreachable!("checked")
            };
            items.extend(rest);
            Ok(*v)
        }
        _ => Err(err("vector-push!: expects a vector and a value")),
    }
}

fn vector_pop(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("vector-pop!", a)?;
    let r = vec_ref("vector-pop!", e, v)?;
    let Obj::Vector { items, .. } = e.obj_mut(r) else {
        unreachable!("checked")
    };
    items.pop().ok_or_else(|| err("vector-pop!: empty vector"))
}

fn vector_to_list(e: &mut Engine, a: &[Value]) -> PResult {
    let v = match a.first() {
        Some(v) => *v,
        None => return Err(err("vector->list: expects a vector")),
    };
    let r = vec_ref("vector->list", e, v)?;
    let Obj::Vector { items, .. } = e.obj(r) else {
        unreachable!("checked")
    };
    let items = items.clone();
    let (start, end) = range_of("vector->list", a, 1, items.len())?;
    Ok(e.list(&items[start..end]))
}

/// `list->vector`, bounded by the live object count so a cycle refuses
/// instead of spinning -- see [`crate::vm::Vm::list_to_vec`] for why the
/// bound is that and not a second pointer.
fn list_to_vector(e: &mut Engine, a: &[Value]) -> PResult {
    let mut v = one("list->vector", a)?;
    let mut items = Vec::new();
    let cap = e.obj_count() + 1;
    loop {
        if items.len() > cap {
            return Err(err("list->vector: circular list"));
        }
        match v {
            Value::Null => break,
            Value::Obj(r) => match e.obj(r) {
                Obj::Pair(car, cdr) => {
                    items.push(*car);
                    v = *cdr;
                }
                _ => return Err(err("list->vector: not a proper list")),
            },
            _ => return Err(err("list->vector: not a proper list")),
        }
    }
    Ok(e.vector(items, true))
}

fn vector_fill(e: &mut Engine, a: &[Value]) -> PResult {
    let (v, x) = match a {
        [v, x, ..] => (*v, *x),
        _ => return Err(err("vector-fill!: expects a vector and a value")),
    };
    let r = vec_ref("vector-fill!", e, v)?;
    let len = match e.obj(r) {
        Obj::Vector { items, .. } => items.len(),
        _ => unreachable!("checked"),
    };
    let (start, end) = range_of("vector-fill!", a, 2, len)?;
    let Obj::Vector { items, .. } = e.obj_mut(r) else {
        unreachable!("checked")
    };
    items[start..end].fill(x);
    Ok(Value::Unspecified)
}

fn string_fill(e: &mut Engine, a: &[Value]) -> PResult {
    let (v, c) = match a {
        [v, Value::Char(c), ..] => (*v, *c),
        _ => return Err(err("string-fill!: expects a string and a character")),
    };
    let r = str_ref("string-fill!", e, v)?;
    let len = match e.obj(r) {
        Obj::Str(cs) => cs.len(),
        _ => unreachable!("checked"),
    };
    let (start, end) = range_of("string-fill!", a, 2, len)?;
    let Obj::Str(cs) = e.obj_mut(r) else {
        unreachable!("checked")
    };
    cs[start..end].fill(c);
    Ok(Value::Unspecified)
}

fn vector_copy(e: &mut Engine, a: &[Value]) -> PResult {
    let v = match a.first() {
        Some(v) => *v,
        None => return Err(err("vector-copy: expects a vector")),
    };
    let r = vec_ref("vector-copy", e, v)?;
    let Obj::Vector { items, bracket } = e.obj(r) else {
        unreachable!("checked")
    };
    let (items, bracket) = (items.clone(), *bracket);
    let (start, end) = range_of("vector-copy", a, 1, items.len())?;
    Ok(e.vector(items[start..end].to_vec(), bracket))
}

fn is_vector(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("vector?", a)?;
    Ok(Value::Bool(
        matches!(v, Value::Obj(r) if matches!(e.obj(r), Obj::Vector { .. })),
    ))
}

// ── strings ──────────────────────────────────────────────────────────────

fn str_ref(who: &str, e: &Engine, v: Value) -> Result<crate::value::ObjRef, VmError> {
    match v {
        Value::Obj(r) if matches!(e.obj(r), Obj::Str(_)) => Ok(r),
        _ => Err(err(format!("{who}: not a string: {}", write_str(e, v)))),
    }
}

/// A string's characters, borrowed. Everything that only reads a string
/// goes through this: `chars_of` copies, and a copy per `string-ref` made
/// indexing through a string quadratic.
fn str_chars<'e>(who: &str, e: &'e Engine, v: Value) -> Result<&'e [char], VmError> {
    let r = str_ref(who, e, v)?;
    let Obj::Str(cs) = e.obj(r) else {
        unreachable!("checked")
    };
    Ok(cs)
}

/// A string's characters, copied: for a caller that goes on to allocate,
/// which needs the engine mutably.
fn chars_of(who: &str, e: &Engine, v: Value) -> Result<Vec<char>, VmError> {
    str_chars(who, e, v).map(<[char]>::to_vec)
}

fn string_length(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("string-length", a)?;
    Ok(Value::Fixnum(str_chars("string-length", e, v)?.len() as i64))
}

fn string_ref(e: &mut Engine, a: &[Value]) -> PResult {
    match a {
        [v, Value::Fixnum(i)] => {
            let cs = str_chars("string-ref", e, *v)?;
            cs.get(*i as usize)
                .copied()
                .map(Value::Char)
                .ok_or_else(|| err(format!("string-ref: index {i} out of range")))
        }
        _ => Err(err("string-ref: expects a string and an index")),
    }
}

/// `(%string-search text pattern [start [end]])` -> the index in TEXT where
/// PATTERN first occurs within START..END, or #f. SRFI-13's
/// `string-contains` order: the haystack first. An empty pattern is found
/// at START.
///
/// **Native, and it copies nothing.** A search in Scheme is one interpreted
/// iteration per character of the haystack, and a host function cannot do
/// it either: the embedding hands a host function every string as a fresh
/// copy (`read_val`), so a host search costs the WHOLE haystack per call
/// however near the match is. ray's modeler had one (`%string-find`), and a
/// `string-split` of a 1.1 MB, 46,629-line file through it -- one search
/// per line -- took 105 s (ray `bd32cc74`, 2026-11-13). Here both strings
/// are borrowed from the heap, so a search costs the distance it scans.
fn string_search(e: &mut Engine, a: &[Value]) -> PResult {
    const WHO: &str = "%string-search";
    let [t, p, ..] = a else {
        return Err(err(format!("{WHO}: expects a string, a pattern, and an optional start and end")));
    };
    let text = str_chars(WHO, e, *t)?;
    let pat = str_chars(WHO, e, *p)?;
    let (start, end) = range_of(WHO, a, 2, text.len())?;
    let hay = &text[start..end];
    let Some(&first) = pat.first() else {
        return Ok(Value::Fixnum(start as i64));
    };
    if pat.len() > hay.len() {
        return Ok(Value::Bool(false));
    }
    let found = (0..=hay.len() - pat.len()).find(|&i| hay[i] == first && hay[i..i + pat.len()] == *pat);
    Ok(found.map_or(Value::Bool(false), |i| Value::Fixnum((start + i) as i64)))
}

fn string_set(e: &mut Engine, a: &[Value]) -> PResult {
    match a {
        [v, Value::Fixnum(i), Value::Char(c)] => {
            let r = str_ref("string-set!", e, *v)?;
            let (i, c) = (*i, *c);
            let Obj::Str(cs) = e.obj_mut(r) else {
                unreachable!("checked")
            };
            match cs.get_mut(i as usize) {
                Some(slot) => {
                    *slot = c;
                    Ok(Value::Unspecified)
                }
                None => Err(err(format!("string-set!: index {i} out of range"))),
            }
        }
        _ => Err(err("string-set!: expects a string, an index and a character")),
    }
}

fn make_string(e: &mut Engine, a: &[Value]) -> PResult {
    let (n, fill) = match a {
        [Value::Fixnum(n)] => (*n, ' '),
        [Value::Fixnum(n), Value::Char(c)] => (*n, *c),
        _ => return Err(err("make-string: expects a length and an optional character")),
    };
    Ok(e.alloc(Obj::Str(filled("make-string", n, fill)?)))
}

/// R7RS `string` builds a string from CHARACTERS.
///
/// Janet's `string` stringifies and concatenates, which is a conversion
/// hazard rather than something to imitate: 75 corpus uses of `(string a b)`
/// become `(string-append …)` with `number->string` where needed. Plan §4.9
/// says the standard spelling wins, because that is what a model writes.
fn string_from_chars(e: &mut Engine, a: &[Value]) -> PResult {
    let mut out = Vec::with_capacity(a.len());
    for &v in a {
        match v {
            Value::Char(c) => out.push(c),
            _ => {
                return Err(err(format!(
                    "string: expects characters, got {} (for concatenation use string-append)",
                    write_str(e, v)
                )));
            }
        }
    }
    Ok(e.alloc(Obj::Str(out)))
}

fn string_append(e: &mut Engine, a: &[Value]) -> PResult {
    let mut out = Vec::new();
    for &v in a {
        out.extend_from_slice(str_chars("string-append", e, v)?);
    }
    Ok(e.alloc(Obj::Str(out)))
}

fn substring(e: &mut Engine, a: &[Value]) -> PResult {
    let (v, start, end) = match a {
        [v, Value::Fixnum(s)] => (*v, *s, None),
        [v, Value::Fixnum(s), Value::Fixnum(x)] => (*v, *s, Some(*x)),
        _ => return Err(err("substring: expects a string, a start and an optional end")),
    };
    let cs = str_chars("substring", e, v)?;
    let end = end.unwrap_or(cs.len() as i64);
    if start < 0 || end > cs.len() as i64 || start > end {
        return Err(err(format!(
            "substring: {start}..{end} is out of range for a string of {}",
            cs.len()
        )));
    }
    let part = cs[start as usize..end as usize].to_vec();
    Ok(e.alloc(Obj::Str(part)))
}

fn string_to_list(e: &mut Engine, a: &[Value]) -> PResult {
    let v = match a.first() {
        Some(v) => *v,
        None => return Err(err("string->list: expects a string")),
    };
    let cs = str_chars("string->list", e, v)?;
    let (start, end) = range_of("string->list", a, 1, cs.len())?;
    let items: Vec<Value> = cs[start..end].iter().copied().map(Value::Char).collect();
    Ok(e.list(&items))
}

fn list_to_string(e: &mut Engine, a: &[Value]) -> PResult {
    let mut v = one("list->string", a)?;
    let mut out = Vec::new();
    loop {
        match v {
            Value::Null => break,
            Value::Obj(r) => match *e.obj(r) {
                Obj::Pair(Value::Char(c), cdr) => {
                    out.push(c);
                    v = cdr;
                }
                Obj::Pair(..) => return Err(err("list->string: not a list of characters")),
                _ => return Err(err("list->string: not a proper list")),
            },
            _ => return Err(err("list->string: not a proper list")),
        }
    }
    Ok(e.alloc(Obj::Str(out)))
}

fn string_compare(
    who: &'static str,
    e: &Engine,
    a: &[Value],
    ok: fn(std::cmp::Ordering) -> bool,
    fold: bool,
) -> PResult {
    if a.len() < 2 {
        return Err(err(format!("{who}: needs at least two strings")));
    }
    // Folding has to build the folded text; a plain comparison borrows.
    let text = |v| -> Result<std::borrow::Cow<[char]>, VmError> {
        let cs = str_chars(who, e, v)?;
        Ok(if fold {
            std::borrow::Cow::Owned(cs.iter().flat_map(|c| c.to_lowercase()).collect())
        } else {
            std::borrow::Cow::Borrowed(cs)
        })
    };
    let mut prev = text(a[0])?;
    for &v in &a[1..] {
        let next = text(v)?;
        if !ok(prev.as_ref().cmp(next.as_ref())) {
            return Ok(Value::Bool(false));
        }
        prev = next;
    }
    Ok(Value::Bool(true))
}

fn string_eq(e: &mut Engine, a: &[Value]) -> PResult {
    string_compare("string=?", e, a, |o| o == std::cmp::Ordering::Equal, false)
}
fn string_lt(e: &mut Engine, a: &[Value]) -> PResult {
    string_compare("string<?", e, a, |o| o == std::cmp::Ordering::Less, false)
}
fn string_gt(e: &mut Engine, a: &[Value]) -> PResult {
    string_compare("string>?", e, a, |o| o == std::cmp::Ordering::Greater, false)
}
fn string_ci_eq(e: &mut Engine, a: &[Value]) -> PResult {
    string_compare("string-ci=?", e, a, |o| o == std::cmp::Ordering::Equal, true)
}

fn string_upcase(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("string-upcase", a)?;
    let cs: Vec<char> = str_chars("string-upcase", e, v)?
        .iter()
        .flat_map(|c| c.to_uppercase())
        .collect();
    Ok(e.alloc(Obj::Str(cs)))
}

fn string_downcase(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("string-downcase", a)?;
    let cs: Vec<char> = str_chars("string-downcase", e, v)?
        .iter()
        .flat_map(|c| c.to_lowercase())
        .collect();
    Ok(e.alloc(Obj::Str(cs)))
}

/// `(string-copy string [start [end]])`.
///
/// The optional range is **required** R7RS, not an extension, and taking
/// only one argument was simply a bug -- six conformance assertions, found
/// by looking at failures that *raised* rather than ones that answered
/// wrongly.
fn string_copy(e: &mut Engine, a: &[Value]) -> PResult {
    let Some(&v) = a.first() else {
        return Err(err("string-copy: expects a string and an optional range"));
    };
    let cs = str_chars("string-copy", e, v)?;
    let (start, end) = range_of("string-copy", a, 1, cs.len())?;
    let part = cs[start..end].to_vec();
    Ok(e.alloc(Obj::Str(part)))
}

fn is_string(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("string?", a)?;
    Ok(Value::Bool(
        matches!(v, Value::Obj(r) if matches!(e.obj(r), Obj::Str(_))),
    ))
}

// ── conversions between the name-ish types ──────────────────────────────

fn string_to_symbol(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("string->symbol", a)?;
    let s: String = str_chars("string->symbol", e, v)?.iter().collect();
    Ok(e.sym(&s))
}

fn symbol_to_string(e: &mut Engine, a: &[Value]) -> PResult {
    match one("symbol->string", a)? {
        Value::Symbol(id) => {
            let name = e.interner.sym_name(e.resolve(id)).to_string();
            Ok(e.string(&name))
        }
        v => Err(err(format!(
            "symbol->string: not a symbol: {}",
            write_str(e, v)
        ))),
    }
}

/// `string->keyword` and `keyword->string`, which are how a converted scene
/// gets at Janet's `(keyword …)` -- 101 uses in the corpus.
fn string_to_keyword(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("string->keyword", a)?;
    let s: String = str_chars("string->keyword", e, v)?.iter().collect();
    Ok(e.kw(&s))
}

fn keyword_to_string(e: &mut Engine, a: &[Value]) -> PResult {
    match one("keyword->string", a)? {
        Value::Keyword(id) => {
            let name = e.interner.kw_name(id).to_string();
            Ok(e.string(&name))
        }
        v => Err(err(format!(
            "keyword->string: not a keyword: {}",
            write_str(e, v)
        ))),
    }
}

/// `string->number`, which is Janet's `scan-number` -- 45 corpus uses. Returns
/// `#f` rather than raising, as R7RS requires.
fn string_to_number(e: &mut Engine, a: &[Value]) -> PResult {
    let v = match a.first() {
        Some(v) => *v,
        None => return Err(err("string->number: expects a string")),
    };
    let text: String = str_chars("string->number", e, v)?.iter().collect();
    let s = match a.get(1) {
        Some(Value::Fixnum(2)) => format!("#b{text}"),
        Some(Value::Fixnum(8)) => format!("#o{text}"),
        Some(Value::Fixnum(16)) => format!("#x{text}"),
        Some(Value::Fixnum(10)) | None => text,
        _ => return Err(err("string->number: radix must be 2, 8, 10 or 16")),
    };
    let trimmed = s.trim();
    let mut scratch = Engine::new();
    let mut reader = crate::reader::Reader::new(trimmed);
    match reader.read(&mut scratch) {
        // The whole string has to be a number: `"1 2"` is #f, not 1.
        // A bignum arrives as a heap object of the *scratch* engine, so it
        // has to be rebuilt in the caller's -- a `Value::Obj` is an index
        // into one heap and means nothing in another. Forgetting this is a
        // use-after-free that happens to read a live slot.
        Ok(Some(Value::Obj(r)))
            if reader.consumed() == trimmed.chars().count()
                && matches!(scratch.obj(r), Obj::Bignum(_)) =>
        {
            let Obj::Bignum(b) = scratch.obj(r) else {
                unreachable!("matched")
            };
            let b = b.clone();
            norm(e, "string->number", b)
        }
        Ok(Some(n @ (Value::Fixnum(_) | Value::Flonum(_))))
            if reader.consumed() == trimmed.chars().count() =>
        {
            Ok(n)
        }
        _ => Ok(Value::Bool(false)),
    }
}

fn number_to_string(e: &mut Engine, a: &[Value]) -> PResult {
    let v = match a.first() {
        Some(v) => *v,
        None => return Err(err("number->string: expects a number")),
    };
    want_number("number->string", v, e)?;
    let radix = match a.get(1) {
        Some(Value::Fixnum(r)) if [2, 8, 10, 16].contains(r) => *r as u32,
        None => 10,
        _ => return Err(err("number->string: radix must be 2, 8, 10 or 16")),
    };
    if radix == 10 {
        let text = write_str(e, v);
        return Ok(e.string(&text));
    }
    if let Value::Obj(r) = v
        && let Obj::Bignum(b) = e.obj(r)
    {
        let text = b.to_string_radix(radix);
        return Ok(e.string(&text));
    }
    let Value::Fixnum(n) = v else {
        return Err(err("number->string: a non-decimal radix needs an exact integer"));
    };
    let (sign, mag) = if n < 0 {
        ("-", (n as i128).unsigned_abs())
    } else {
        ("", n as u128)
    };
    let digits = match radix {
        2 => format!("{mag:b}"),
        8 => format!("{mag:o}"),
        _ => format!("{mag:x}"),
    };
    Ok(e.string(&format!("{sign}{digits}")))
}

// ── characters ──────────────────────────────────────────────────────────

fn char_to_integer(e: &mut Engine, a: &[Value]) -> PResult {
    match one("char->integer", a)? {
        Value::Char(c) => Ok(Value::Fixnum(c as i64)),
        v => Err(err(format!(
            "char->integer: not a character: {}",
            write_str(e, v)
        ))),
    }
}

fn integer_to_char(_e: &mut Engine, a: &[Value]) -> PResult {
    match one("integer->char", a)? {
        Value::Fixnum(n) => u32::try_from(n)
            .ok()
            .and_then(char::from_u32)
            .map(Value::Char)
            .ok_or_else(|| err(format!("integer->char: {n} is not a Unicode scalar value"))),
        _ => Err(err("integer->char: expects an exact integer")),
    }
}

fn char_pred(who: &'static str, a: &[Value], f: fn(char) -> bool) -> PResult {
    match a {
        [Value::Char(c)] => Ok(Value::Bool(f(*c))),
        _ => Err(err(format!("{who}: expects one character"))),
    }
}

fn is_char(_e: &mut Engine, a: &[Value]) -> PResult {
    Ok(Value::Bool(matches!(one("char?", a)?, Value::Char(_))))
}
fn char_alpha(_e: &mut Engine, a: &[Value]) -> PResult {
    char_pred("char-alphabetic?", a, |c| c.is_alphabetic())
}
fn char_numeric(_e: &mut Engine, a: &[Value]) -> PResult {
    char_pred("char-numeric?", a, |c| c.is_numeric())
}
fn char_white(_e: &mut Engine, a: &[Value]) -> PResult {
    char_pred("char-whitespace?", a, |c| c.is_whitespace())
}
/// R7RS: a character whose case mapping is **not a single character** comes
/// back unchanged. Rust's `to_uppercase` is the full Unicode mapping, so
/// `ß` expands to `SS` -- and taking the first character of that returned
/// `#\S`, which is neither the argument nor its uppercase. `string-upcase`
/// is the operation that may lengthen; `char-upcase` is not.
fn single_case(c: char, mut mapped: impl Iterator<Item = char>) -> char {
    match (mapped.next(), mapped.next()) {
        (Some(one), None) => one,
        _ => c,
    }
}

fn char_upcase(_e: &mut Engine, a: &[Value]) -> PResult {
    match a {
        [Value::Char(c)] => Ok(Value::Char(single_case(*c, c.to_uppercase()))),
        _ => Err(err("char-upcase: expects one character")),
    }
}
fn char_downcase(_e: &mut Engine, a: &[Value]) -> PResult {
    match a {
        [Value::Char(c)] => Ok(Value::Char(single_case(*c, c.to_lowercase()))),
        _ => Err(err("char-downcase: expects one character")),
    }
}
fn char_cmp(who: &'static str, a: &[Value], ok: fn(char, char) -> bool) -> PResult {
    if a.len() < 2 {
        return Err(err(format!("{who}: needs at least two characters")));
    }
    for w in a.windows(2) {
        match (w[0], w[1]) {
            (Value::Char(x), Value::Char(y)) => {
                if !ok(x, y) {
                    return Ok(Value::Bool(false));
                }
            }
            _ => return Err(err(format!("{who}: expects characters"))),
        }
    }
    Ok(Value::Bool(true))
}
fn char_eq(_e: &mut Engine, a: &[Value]) -> PResult {
    char_cmp("char=?", a, |x, y| x == y)
}
fn char_lt(_e: &mut Engine, a: &[Value]) -> PResult {
    char_cmp("char<?", a, |x, y| x < y)
}
fn char_gt(_e: &mut Engine, a: &[Value]) -> PResult {
    char_cmp("char>?", a, |x, y| x > y)
}

// ── format ───────────────────────────────────────────────────────────────

/// SRFI-28's `~a`, `~s`, `~%` and `~~`, plus `~d` and a `~,Nf` extension.
///
/// The spelling is SRFI-28's rather than Janet's `%s`/`%.3f`, because a model
/// writing Scheme writes `~a` (plan §4.9). `~,3f` is Common Lisp's and is
/// here because a readout needs fixed precision and SRFI-28 has no directive
/// for it -- the corpus formats one on every drag event.
fn format(e: &mut Engine, a: &[Value]) -> PResult {
    let (fmt, args) = match a {
        [] => return Err(err("format: expects a format string")),
        [f, rest @ ..] => (*f, rest),
    };
    let cs = chars_of("format", e, fmt)?;
    let mut out = String::new();
    let mut next = 0usize;
    let mut i = 0usize;
    let take = |next: &mut usize| -> Result<Value, VmError> {
        let v = args
            .get(*next)
            .copied()
            .ok_or_else(|| err("format: not enough arguments for the directives"))?;
        *next += 1;
        Ok(v)
    };
    while i < cs.len() {
        if cs[i] != '~' {
            out.push(cs[i]);
            i += 1;
            continue;
        }
        i += 1;
        let Some(&d) = cs.get(i) else {
            return Err(err("format: a `~` at the end of the string"));
        };
        match d {
            'a' | 'A' => {
                let v = take(&mut next)?;
                out.push_str(&display_str(e, v));
            }
            's' | 'S' => {
                let v = take(&mut next)?;
                out.push_str(&write_str(e, v));
            }
            'd' | 'D' => {
                let v = take(&mut next)?;
                want_number("format", v, e)?;
                out.push_str(&display_str(e, v));
            }
            '%' | 'n' => out.push('\n'),
            '~' => out.push('~'),
            // `~,Nf` -- fixed precision.
            ',' => {
                let mut digits = String::new();
                i += 1;
                while let Some(c) = cs.get(i) {
                    if c.is_ascii_digit() {
                        digits.push(*c);
                        i += 1;
                    } else {
                        break;
                    }
                }
                match cs.get(i) {
                    Some('f') | Some('F') => {
                        let prec: usize = digits.parse().unwrap_or(6);
                        let v = take(&mut next)?;
                        want_number("format", v, e)?;
                        let x = as_f64(e, v).expect("checked");
                        out.push_str(&format!("{x:.prec$}"));
                    }
                    _ => return Err(err("format: expected ~,Nf")),
                }
            }
            other => return Err(err(format!("format: unknown directive ~{other}"))),
        }
        i += 1;
    }
    if next < args.len() {
        return Err(err(format!(
            "format: {} argument(s) left over",
            args.len() - next
        )));
    }
    Ok(e.string(&out))
}

// ── errors and the remaining predicates ─────────────────────────────────

/// `(error message irritant …)` builds an **error object** and raises it, so
/// a `guard` can ask it for its message and irritants rather than being
/// handed a flattened string. It is still an ordinary refusal: the VM stays
/// usable, which is requirement 8.
fn error_prim(e: &mut Engine, a: &[Value]) -> PResult {
    let message = match a.first() {
        Some(v) => *v,
        None => e.string("error"),
    };
    let irritants = e.list(a.get(1..).unwrap_or(&[]));
    let obj = e.error_obj(message, irritants, ErrorKind::Plain);
    let text = write_str(e, obj);
    Err(VmError::Raised(obj, text))
}

/// `(raise obj)` -- the primitive underneath the prelude's `raise`, which
/// adds the handler-stack behaviour on top.
///
/// An error object is raised with the text `error` gave it, unprefixed, and
/// a machine refusal (`ErrorKind::Machine`) goes back to being the
/// `VmError::Error` it started as. Both matter now that every condition
/// passes through the handler stack (S28): a handler that returns, or a
/// `guard` that matches nothing, re-raises the object, and the host must
/// see the message it would have seen had nothing been installed.
fn raise_prim(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("%raise", a)?;
    if let Value::Obj(r) = v
        && let Obj::ErrorObj { kind, .. } = e.obj(r)
    {
        let kind = *kind;
        let text = write_str(e, v);
        return Err(if kind == ErrorKind::Machine {
            VmError::Error(text)
        } else {
            VmError::Raised(v, text)
        });
    }
    let text = format!("raised: {}", write_str(e, v));
    Err(VmError::Raised(v, text))
}

fn err_obj<'a>(who: &str, e: &'a Engine, v: Value) -> Result<&'a Obj, VmError> {
    match v {
        Value::Obj(r) if matches!(e.obj(r), Obj::ErrorObj { .. }) => Ok(e.obj(r)),
        _ => Err(err(format!(
            "{who}: not an error object: {}",
            write_str(e, v)
        ))),
    }
}

fn is_error_object(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("error-object?", a)?;
    Ok(Value::Bool(
        matches!(v, Value::Obj(r) if matches!(e.obj(r), Obj::ErrorObj { .. })),
    ))
}

fn error_object_message(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("error-object-message", a)?;
    match err_obj("error-object-message", e, v)? {
        Obj::ErrorObj { message, .. } => Ok(*message),
        _ => unreachable!("checked"),
    }
}

fn error_object_irritants(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("error-object-irritants", a)?;
    match err_obj("error-object-irritants", e, v)? {
        Obj::ErrorObj { irritants, .. } => Ok(*irritants),
        _ => unreachable!("checked"),
    }
}

/// R7RS distinguishes read errors and file errors from other conditions. The
/// reader does not raise through this path yet and there is no file I/O, so
/// both answer honestly rather than guessing.
fn error_kind_is(e: &Engine, v: Value, want: ErrorKind) -> bool {
    matches!(v, Value::Obj(r)
        if matches!(e.obj(r), Obj::ErrorObj { kind, .. } if *kind == want))
}

fn is_read_error(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("read-error?", a)?;
    Ok(Value::Bool(error_kind_is(e, v, ErrorKind::Read)))
}

fn is_file_error(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("file-error?", a)?;
    Ok(Value::Bool(error_kind_is(e, v, ErrorKind::File)))
}

fn is_boolean(_e: &mut Engine, a: &[Value]) -> PResult {
    Ok(Value::Bool(matches!(one("boolean?", a)?, Value::Bool(_))))
}

fn is_procedure(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("procedure?", a)?;
    Ok(Value::Bool(match v {
        Value::Primitive(_) => true,
        // A continuation IS a procedure -- `(call/cc procedure?)` is #t, and
        // the suite asks. Missed when escape continuations landed, because
        // the new object had to be added to five matches and this was the
        // one with no compiler error to catch it.
        Value::Obj(r) => matches!(
            e.obj(r),
            Obj::Closure { .. } | Obj::Continuation { .. } | Obj::Parameter { .. }
        ),
        _ => false,
    }))
}

fn is_exact_integer(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("exact-integer?", a)?;
    Ok(Value::Bool(is_exact_int(e, v)))
}

fn num_pred(who: &'static str, e: &Engine, a: &[Value], f: fn(f64) -> bool) -> PResult {
    let v = one(who, a)?;
    want_number(who, v, e)?;
    Ok(Value::Bool(f(as_f64(e, v).expect("checked"))))
}

fn is_positive(e: &mut Engine, a: &[Value]) -> PResult {
    num_pred("positive?", e, a, |x| x > 0.0)
}
fn is_negative(e: &mut Engine, a: &[Value]) -> PResult {
    num_pred("negative?", e, a, |x| x < 0.0)
}
/// **Not through `f64`.** `num_pred` converts, and 2^64+1 as a double is
/// 2^64 exactly -- so the low bit is gone and `odd?` answered `#f`. The
/// parity of an exact integer has to be read from the exact integer.
fn parity(who: &'static str, e: &mut Engine, a: &[Value], want_even: bool) -> PResult {
    let v = one(who, a)?;
    want_number(who, v, e)?;
    if let Value::Fixnum(n) = v {
        return Ok(Value::Bool((n % 2 == 0) == want_even));
    }
    if let Some(b) = as_exact(e, v) {
        let (_, r) = b.divrem(&BigInt::from_i64(2)).expect("two is non-zero");
        return Ok(Value::Bool(r.is_zero() == want_even));
    }
    // An inexact integer: `num_pred` takes a fn pointer, so the two cases
    // are separate rather than a captured flag.
    if want_even {
        num_pred(who, e, a, |x| x % 2.0 == 0.0)
    } else {
        num_pred(who, e, a, |x| x % 2.0 != 0.0)
    }
}

fn is_even(e: &mut Engine, a: &[Value]) -> PResult {
    parity("even?", e, a, true)
}
fn is_odd(e: &mut Engine, a: &[Value]) -> PResult {
    parity("odd?", e, a, false)
}
fn is_nan(e: &mut Engine, a: &[Value]) -> PResult {
    num_pred("nan?", e, a, |x| x.is_nan())
}

// ── parameters ───────────────────────────────────────────────────────────

/// `(%make-parameter init [converter])`, the raw constructor.
///
/// R7RS says the parameter's initial value is `(converter init)`, and applying
/// a procedure needs the control stack -- so the prelude's `make-parameter`
/// wraps this and does the call in Scheme. Installing the raw one under a `%`
/// name keeps that ordering honest instead of silently storing an
/// unconverted init.
fn make_parameter(vm: &mut Vm, a: &[Value]) -> PResult {
    match a {
        [init] => Ok(vm.make_parameter(*init, None)),
        [init, conv] => Ok(vm.make_parameter(*init, Some(*conv))),
        _ => Err(err("make-parameter: expects an initial value and an optional converter")),
    }
}

fn param_converter(e: &mut Engine, a: &[Value]) -> PResult {
    match one("%param-converter", a)? {
        Value::Obj(r) => match e.obj(r) {
            Obj::Parameter { converter, .. } => Ok(converter.unwrap_or(Value::Bool(false))),
            _ => Err(err("%param-converter: not a parameter")),
        },
        _ => Err(err("%param-converter: not a parameter")),
    }
}

fn is_parameter(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("parameter?", a)?;
    Ok(Value::Bool(
        matches!(v, Value::Obj(r) if matches!(e.obj(r), Obj::Parameter { .. })),
    ))
}

// ── randomness ───────────────────────────────────────────────────────────
//
// R7RS has no RNG at all, and the corpus needs one that is REPRODUCIBLE:
// `math/random` appears in 6 scene files but `:seed` in 17, and ray's
// `:ray-rng` is why `grow-branches` can be replayed (survey §4). So the
// generator is a *value* reachable through a parameter, never a global --
// which is exactly what lets `parameterize` scope a seed to one build.
//
// SRFI-27's names, because a model writing Scheme knows them.

/// SplitMix64. Small, fast, and good enough for scattering points; it is not
/// a cryptographic generator and nothing here pretends otherwise.
fn next_u64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn make_random_source(e: &mut Engine, a: &[Value]) -> PResult {
    let seed = match a {
        [] => 0x2545_F491_4F6C_DD1D,
        [Value::Fixnum(n)] => *n as u64,
        _ => return Err(err("make-random-source: expects an optional exact seed")),
    };
    Ok(e.alloc(Obj::Rng(seed)))
}

fn rng_ref(who: &str, vm: &Vm, v: Value) -> Result<ObjRef, VmError> {
    match v {
        Value::Obj(r) if matches!(vm.engine.obj(r), Obj::Rng(_)) => Ok(r),
        _ => Err(err(format!(
            "{who}: not a random source: {}",
            write_str(&vm.engine, v)
        ))),
    }
}

/// The current value of a global parameter, by name.
///
/// This is how a primitive honours `current-output-port` and
/// `current-random-source`: the default comes from the parameter, so
/// `parameterize` redirects it -- which is the same thing ray does with
/// `(with-dyns [:out buf] (snapshot))`.
fn param_now(vm: &Vm, name: &str) -> Result<Value, VmError> {
    let Some(sym) = vm.engine.interner.lookup(name) else {
        return Err(err(format!("{name} is not bound")));
    };
    let Some(param) = vm.global(sym) else {
        return Err(err(format!("{name} is not bound")));
    };
    match param {
        Value::Obj(r) => match vm.engine.obj(r) {
            Obj::Parameter { slot, .. } => Ok(vm.param_value(*slot)),
            _ => Err(err(format!("{name} is not a parameter"))),
        },
        _ => Err(err(format!("{name} is not a parameter"))),
    }
}

/// The source to use when none is given: the value of `current-random-source`.
fn current_source(vm: &mut Vm, who: &str, a: &[Value], at: usize) -> Result<ObjRef, VmError> {
    if let Some(v) = a.get(at) {
        return rng_ref(who, vm, *v);
    }
    let v = param_now(vm, "current-random-source")?;
    rng_ref(who, vm, v)
}

fn random_real(vm: &mut Vm, a: &[Value]) -> PResult {
    let r = current_source(vm, "random-real", a, 0)?;
    let Obj::Rng(state) = vm.engine.obj_mut(r) else {
        unreachable!("checked")
    };
    let n = next_u64(state);
    // 53 bits of mantissa, so the result is uniform in [0, 1).
    Ok(Value::Flonum((n >> 11) as f64 / (1u64 << 53) as f64))
}

fn random_integer(vm: &mut Vm, a: &[Value]) -> PResult {
    let (bound, at) = match a.first() {
        Some(Value::Fixnum(n)) if *n > 0 => (*n as u64, 1),
        _ => return Err(err("random-integer: expects a positive exact bound")),
    };
    let r = current_source(vm, "random-integer", a, at)?;
    let Obj::Rng(state) = vm.engine.obj_mut(r) else {
        unreachable!("checked")
    };
    // Rejection sampling, so the distribution is actually uniform rather
    // than biased toward the low values by a modulo.
    let limit = u64::MAX - (u64::MAX % bound);
    let mut n = next_u64(state);
    while n >= limit {
        n = next_u64(state);
    }
    Ok(Value::Fixnum((n % bound) as i64))
}

/// `(random-source-state-ref s)` -- the whole generator state, as a datum
/// that can be written and read back. SplitMix64's state is one word, so
/// this is `#(splitmix64 n)` with `n` that word reinterpreted as a signed
/// integer, there being no bignum to hold it unsigned (plan §2.3). The tag
/// is there so a state from some future generator cannot be mistaken for
/// this one.
fn random_source_state_ref(vm: &mut Vm, a: &[Value]) -> PResult {
    let v = one("random-source-state-ref", a)?;
    let r = rng_ref("random-source-state-ref", vm, v)?;
    let Obj::Rng(state) = *vm.engine.obj(r) else {
        unreachable!("checked")
    };
    let tag = vm.engine.sym("splitmix64");
    Ok(vm.engine.vector(vec![tag, Value::Fixnum(state as i64)], false))
}

/// `(random-source-state-set! s state)` -- restore a state from
/// `random-source-state-ref`, which is how a procedural build replays one
/// branch without regenerating everything before it.
fn random_source_state_set(vm: &mut Vm, a: &[Value]) -> PResult {
    let [src, state] = a else {
        return Err(err("random-source-state-set!: expects a source and a state"));
    };
    let r = rng_ref("random-source-state-set!", vm, *src)?;
    let word = match *state {
        Value::Obj(sr) => match vm.engine.obj(sr) {
            Obj::Vector { items, .. } if items.len() == 2 => match (items[0], items[1]) {
                (Value::Symbol(sym), Value::Fixnum(n))
                    if vm.engine.interner.sym_name(sym) == "splitmix64" =>
                {
                    n as u64
                }
                _ => return Err(err("random-source-state-set!: not a splitmix64 state")),
            },
            _ => return Err(err("random-source-state-set!: not a random source state")),
        },
        _ => return Err(err("random-source-state-set!: not a random source state")),
    };
    let Obj::Rng(slot) = vm.engine.obj_mut(r) else {
        unreachable!("checked")
    };
    *slot = word;
    Ok(Value::Unspecified)
}

/// `(random-source-randomize! s)` -- seed from the clock, so two runs
/// differ. This is the one operation in here that gives up
/// reproducibility, which is why it has to be asked for by name.
fn random_source_randomize(vm: &mut Vm, a: &[Value]) -> PResult {
    let v = one("random-source-randomize!", a)?;
    let r = rng_ref("random-source-randomize!", vm, v)?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x2545_F491_4F6C_DD1D);
    let Obj::Rng(slot) = vm.engine.obj_mut(r) else {
        unreachable!("checked")
    };
    // Through the mixer first: consecutive clock readings differ in the low
    // bits only, and SplitMix64's first output would inherit that.
    let mut seed = nanos;
    *slot = next_u64(&mut seed);
    Ok(Value::Unspecified)
}

/// `(random-source-pseudo-randomize! s i j)` -- a state chosen
/// deterministically by the pair, which is SRFI 27's way of asking for
/// independent substreams. Two different pairs give far-apart states and
/// the same pair always gives the same one, so a tile or a frame can own
/// its own stream and still be replayable.
fn random_source_pseudo_randomize(vm: &mut Vm, a: &[Value]) -> PResult {
    let [src, i, j] = a else {
        return Err(err(
            "random-source-pseudo-randomize!: expects a source and two exact integers",
        ));
    };
    let (Value::Fixnum(i), Value::Fixnum(j)) = (*i, *j) else {
        return Err(err(
            "random-source-pseudo-randomize!: expects a source and two exact integers",
        ));
    };
    let r = rng_ref("random-source-pseudo-randomize!", vm, *src)?;
    let mut a_seed = i as u64;
    let mut b_seed = (j as u64).rotate_left(32);
    let word = next_u64(&mut a_seed) ^ next_u64(&mut b_seed);
    let Obj::Rng(slot) = vm.engine.obj_mut(r) else {
        unreachable!("checked")
    };
    *slot = word;
    Ok(Value::Unspecified)
}

fn is_random_source(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("random-source?", a)?;
    Ok(Value::Bool(
        matches!(v, Value::Obj(r) if matches!(e.obj(r), Obj::Rng(_))),
    ))
}

// ── quasiquote's runtime helpers ────────────────────────────────────────
//
// `quasiquote` expands into calls to these rather than to `cons`, `append`
// and `list->vector`, because the expansion is built in Rust and would
// otherwise reference whatever those names mean *at the use site*. A user
// writing `(let ([cons list]) `(1 ,x))` would then get something surprising.
// The `%` names cannot be shadowed by accident.

fn qq_cons(e: &mut Engine, a: &[Value]) -> PResult {
    match a {
        [car, cdr] => Ok(e.cons(*car, *cdr)),
        _ => Err(err("%qq-cons: expects two arguments")),
    }
}

/// Append one list to a tail, which may be improper -- `` `(1 ,@x . 2) ``.
fn qq_append(e: &mut Engine, a: &[Value]) -> PResult {
    let (list, tail) = match a {
        [l, t] => (*l, *t),
        _ => return Err(err("%qq-append: expects two arguments")),
    };
    let mut items = Vec::new();
    let mut cur = list;
    loop {
        match cur {
            Value::Null => break,
            Value::Obj(r) => match e.obj(r) {
                Obj::Pair(car, cdr) => {
                    items.push(*car);
                    cur = *cdr;
                }
                // Splicing a vector is an extension, and a convenient one
                // when a scene has accumulated its points into one.
                Obj::Vector { items: vs, .. } => {
                    items.extend(vs.iter().copied());
                    break;
                }
                _ => return Err(err("unquote-splicing: not a list")),
            },
            _ => return Err(err("unquote-splicing: not a list")),
        }
    }
    let mut acc = tail;
    for v in items.into_iter().rev() {
        acc = e.cons(v, acc);
    }
    Ok(acc)
}

/// Build a vector from a list, remembering which brackets it was written
/// with -- `` `[1 ,x] `` must stay a bracket vector and `` `#(1 ,x) `` must
/// not (plan §4.5).
fn qq_list_to_vector(e: &mut Engine, a: &[Value]) -> PResult {
    let (list, bracket) = match a {
        [l, b] => (*l, b.is_truthy()),
        _ => return Err(err("%qq-list->vector: expects a list and a flag")),
    };
    let mut items = Vec::new();
    let mut cur = list;
    loop {
        match cur {
            Value::Null => break,
            Value::Obj(r) => match *e.obj(r) {
                Obj::Pair(car, cdr) => {
                    items.push(car);
                    cur = cdr;
                }
                _ => return Err(err("%qq-list->vector: not a proper list")),
            },
            _ => return Err(err("%qq-list->vector: not a proper list")),
        }
    }
    Ok(e.vector(items, bracket))
}


// ── ports ────────────────────────────────────────────────────────────────
//
// Textual ports only. Most of what the R7RS suite exercises through them is
// the reader and the printer that already existed since S1 -- `read` is this
// reader pointed at a port, and `(write x out)` plus `get-output-string` is
// how the suite reaches the writer. So this block mostly *exposes* work
// already done and tested in Rust.
//
// `current-output-port` is a parameter, which is what makes
// `(parameterize ([current-output-port buf]) …)` work -- the same thing ray
// does with `(with-dyns [:out buf] (snapshot))`.

fn port_ref(who: &str, e: &Engine, v: Value) -> Result<crate::value::ObjRef, VmError> {
    match v {
        Value::Obj(r) if matches!(e.obj(r), Obj::Port { .. }) => Ok(r),
        _ => Err(err(format!("{who}: not a port: {}", write_str(e, v)))),
    }
}

fn open_input_string(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("open-input-string", a)?;
    let chars = chars_of("open-input-string", e, v)?;
    Ok(e.port(PortKind::StringIn { chars, pos: 0 }))
}

fn open_output_string(e: &mut Engine, a: &[Value]) -> PResult {
    if !a.is_empty() {
        return Err(err("open-output-string: takes no arguments"));
    }
    Ok(e.port(PortKind::StringOut(String::new())))
}

fn get_output_string(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("get-output-string", a)?;
    let r = port_ref("get-output-string", e, v)?;
    let text = match e.obj(r) {
        Obj::Port {
            kind: PortKind::StringOut(s),
            ..
        } => s.clone(),
        _ => return Err(err("get-output-string: not a string output port")),
    };
    Ok(e.string(&text))
}

/// Write text to a port. The one place output actually leaves the system.
fn emit(e: &mut Engine, port: Value, text: &str) -> Result<(), VmError> {
    let r = port_ref("write", e, port)?;
    // Whether this write went into a buffer rather than straight out of the
    // process. Only a buffered port can also be *reported*, and the report
    // happens after the match so the sink is called outside the borrow --
    // by which time the port's contents already include this text.
    let buffered = match e.obj_mut(r) {
        Obj::Port { open: false, .. } => return Err(err("write: the port is closed")),
        Obj::Port {
            kind: PortKind::StringOut(s) | PortKind::FileOut { buf: s, .. },
            ..
        } => {
            s.push_str(text);
            true
        }
        Obj::Port {
            kind: PortKind::Stdout,
            ..
        } => {
            print!("{text}");
            false
        }
        Obj::Port {
            kind: PortKind::Stderr,
            ..
        } => {
            eprint!("{text}");
            false
        }
        _ => return Err(err("write: not an output port")),
    };
    if buffered {
        e.report(r, text);
    }
    Ok(())
}

fn read_char(e: &mut Engine, a: &[Value], peek: bool) -> PResult {
    let v = one(if peek { "peek-char" } else { "read-char" }, a)?;
    let r = port_ref("read-char", e, v)?;
    match e.obj_mut(r) {
        Obj::Port { open: false, .. } => Err(err("read-char: the port is closed")),
        Obj::Port {
            kind: PortKind::StringIn { chars, pos },
            ..
        } => match chars.get(*pos).copied() {
            Some(c) => {
                if !peek {
                    *pos += 1;
                }
                Ok(Value::Char(c))
            }
            None => Ok(Value::Eof),
        },
        _ => Err(err("read-char: not a textual input port")),
    }
}

fn read_line(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("read-line", a)?;
    let r = port_ref("read-line", e, v)?;
    let line = match e.obj_mut(r) {
        Obj::Port {
            kind: PortKind::StringIn { chars, pos },
            ..
        } => {
            if *pos >= chars.len() {
                None
            } else {
                let mut out = String::new();
                while *pos < chars.len() {
                    let c = chars[*pos];
                    *pos += 1;
                    if c == '\n' {
                        break;
                    }
                    out.push(c);
                }
                Some(out)
            }
        }
        _ => return Err(err("read-line: not a textual input port")),
    };
    match line {
        Some(text) => Ok(e.string(&text)),
        None => Ok(Value::Eof),
    }
}

/// `read`: this reader, pointed at a port, advancing its cursor by exactly
/// one datum. A truncated datum is a **read error**, which `read-error?`
/// can then identify — the suite tests exactly that.
fn read_datum(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("read", a)?;
    let r = port_ref("read", e, v)?;
    // The reader wants a `&str`, and the port holds chars, so some copy is
    // unavoidable -- but copying *everything left* for every datum made
    // reading a 1.1 MB file of numbers quadratic (the R7RS `sum1`
    // benchmark: 85 s). So: a window, cut at whitespace so no token is
    // split, doubled whenever the reader says the datum is incomplete or
    // sees nothing but a comment before the cut.
    //
    // The window starts small and its read is the answer. It used to start
    // at 1024 characters, pass through a `String`, and be read twice (a
    // probe, then the real read) -- ~4000 characters of setup per datum,
    // which made ray's `%read-numbers`, a `read` per vertex coordinate, 83%
    // of loading a scene of saved meshes.
    let base = match e.obj(r) {
        Obj::Port {
            kind: PortKind::StringIn { pos, .. },
            ..
        } => *pos,
        _ => return Err(err("read: not a textual input port")),
    };
    let mut window = 64usize;
    let (reader, result) = loop {
        let Obj::Port { kind: PortKind::StringIn { chars, .. }, .. } = e.obj(r) else {
            unreachable!("checked above")
        };
        let rest = &chars[base..];
        let whole = window >= rest.len();
        let text: Vec<char> = if whole {
            rest.to_vec()
        } else {
            let mut end = window;
            while end < rest.len() && !rest[end].is_whitespace() {
                end += 1;
            }
            rest[..=end.min(rest.len() - 1)].to_vec()
        };
        let mut reader = crate::reader::Reader::from_chars(text, Default::default());
        let result = reader.read(e);
        match result {
            // Incomplete, or only a comment before the cut: widen.
            Ok(None) | Err(crate::reader::ReadError::Incomplete) if !whole => window *= 2,
            _ => break (reader, result),
        }
    };
    match result {
        Ok(None) => Ok(Value::Eof),
        Ok(Some(datum)) => {
            let consumed = reader.consumed();
            if let Obj::Port {
                kind: PortKind::StringIn { pos, .. },
                ..
            } = e.obj_mut(r)
            {
                *pos = base + consumed;
            }
            Ok(datum)
        }
        Err(re) => {
            let msg = e.string(&format!("read: {re}"));
            let obj = e.error_obj(msg, Value::Null, ErrorKind::Read);
            let shown = write_str(e, obj);
            Err(VmError::Raised(obj, shown))
        }
    }
}

fn stdout_port(e: &mut Engine, _a: &[Value]) -> PResult {
    Ok(e.port(PortKind::Stdout))
}

fn stderr_port(e: &mut Engine, _a: &[Value]) -> PResult {
    Ok(e.port(PortKind::Stderr))
}

// ── bitwise operations (SRFI 151) ───────────────────────────────────────
//
// An `i64` *is* two's complement, so `and`, `ior`, `xor` and `not` give
// SRFI 151's infinite-precision answers directly for every value that
// fits. What does not fit is a left shift past the word: §4.5 says an
// integer overflow is an error rather than a silent widening, so that is
// what it is here -- the alternative would be a wrong answer in the one
// place bit twiddling is usually counting on exactness.

/// The bitwise operations are **word** operations: `(srfi 151)` is written
/// against two's complement and scm's is 64 bits wide (§4.5). A bignum is
/// refused rather than silently truncated, and says why -- extending them
/// to arbitrary width is a separate piece of work that needs a two's
/// complement reading of a sign-magnitude number.
fn bits_arg(who: &str, v: Value) -> Result<i64, VmError> {
    match v {
        Value::Fixnum(n) => Ok(n),
        other => Err(err(format!(
            "{who}: expects exact integers, not {}",
            match other {
                Value::Flonum(f) => format!("the inexact {f}"),
                Value::Obj(_) => "a bignum: the bitwise operations are 64 bits wide".to_string(),
                _ => format!("{other:?}"),
            }
        ))),
    }
}

/// `and`, `ior`, `xor` fold from an identity, so the no-argument case is
/// the identity and one argument is itself -- which is what SRFI 151 says.
fn fold_bits(who: &str, a: &[Value], identity: i64, f: fn(i64, i64) -> i64) -> PResult {
    let mut acc = identity;
    for v in a {
        acc = f(acc, bits_arg(who, *v)?);
    }
    Ok(Value::Fixnum(acc))
}

fn p_bit_and(_e: &mut Engine, a: &[Value]) -> PResult {
    fold_bits("bitwise-and", a, -1, |x, y| x & y)
}

fn p_bit_ior(_e: &mut Engine, a: &[Value]) -> PResult {
    fold_bits("bitwise-ior", a, 0, |x, y| x | y)
}

fn p_bit_xor(_e: &mut Engine, a: &[Value]) -> PResult {
    fold_bits("bitwise-xor", a, 0, |x, y| x ^ y)
}

fn p_bit_not(_e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("bitwise-not", a)?;
    Ok(Value::Fixnum(!bits_arg("bitwise-not", v)?))
}

/// `(arithmetic-shift n count)` -- left for a positive count, an
/// *arithmetic* right shift for a negative one, so the sign is preserved
/// and shifting a negative number right far enough gives -1.
fn p_shift(e: &mut Engine, a: &[Value]) -> PResult {
    let [n, count] = a else {
        return Err(err("arithmetic-shift: expects a number and a count"));
    };
    let count_v = *count;
    // A bignum operand, or a left shift that leaves the word, is exact
    // arithmetic now rather than an error (§4.5 is superseded for the
    // widening case by S18).
    if is_exact_int(e, *n) && !matches!(n, Value::Fixnum(_)) {
        let b = as_exact(e, *n).expect("exact");
        let c = bits_arg("arithmetic-shift", count_v)?;
        return if c >= 0 {
            if b.bit_len().saturating_add(c as u64) > MAX_EXACT_BITS {
                return Err(too_big("arithmetic-shift"));
            }
            norm(e, "arithmetic-shift", b.shl(c as u32))
        } else {
            norm(e, "arithmetic-shift", b.shr((-c) as u32))
        };
    }
    let n = bits_arg("arithmetic-shift", *n)?;
    let count = bits_arg("arithmetic-shift", count_v)?;
    if count >= 0 {
        if n != 0 && (count >= 64 || (n << count) >> count != n) {
            // It no longer fits a word, so widen rather than refuse.
            let b = BigInt::from_i64(n);
            if b.bit_len().saturating_add(count as u64) > MAX_EXACT_BITS {
                return Err(too_big("arithmetic-shift"));
            }
            return norm(e, "arithmetic-shift", b.shl(count as u32));
        }
        if count >= 64 {
            // Only zero can survive a shift off the end of the word.
            if n == 0 {
                return Ok(Value::Fixnum(0));
            }
            return Err(err(format!(
                "arithmetic-shift: {n} shifted left {count} does not fit in a 64-bit exact integer"
            )));
        }
        let shifted = n << count;
        // §4.5: overflow is an error. The round trip is the check.
        if shifted >> count != n {
            return Err(err(format!(
                "arithmetic-shift: {n} shifted left {count} does not fit in a 64-bit exact integer"
            )));
        }
        Ok(Value::Fixnum(shifted))
    } else {
        let by = (-count).min(63) as u32;
        Ok(Value::Fixnum(n >> by))
    }
}

/// The population count: of `n` when it is non-negative, of its complement
/// when it is negative, which is SRFI 151's rule and the one that makes
/// `bit-count` finite for a negative number under the infinite model.
fn p_bit_count(_e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("bit-count", a)?;
    let n = bits_arg("bit-count", v)?;
    let bits = if n >= 0 { n.count_ones() } else { (!n).count_ones() };
    Ok(Value::Fixnum(bits as i64))
}

/// How many bits the magnitude needs, excluding the sign.
fn p_integer_length(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("integer-length", a)?;
    if is_exact_int(e, v) && !matches!(v, Value::Fixnum(_)) {
        let b = as_exact(e, v).expect("exact");
        // For a negative value this is the length of its complement, which
        // for a bignum magnitude differs from `bit_len` by one only at an
        // exact power of two -- so compute it the same way as for a word.
        let len = if b.is_negative() {
            b.neg().sub(&BigInt::from_i64(1)).bit_len()
        } else {
            b.bit_len()
        };
        return Ok(Value::Fixnum(len as i64));
    }
    let n = bits_arg("integer-length", v)?;
    let m = if n >= 0 { n } else { !n };
    Ok(Value::Fixnum(64 - m.leading_zeros() as i64))
}

/// The index of the lowest set bit, or -1 for zero.
fn p_first_set_bit(_e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("first-set-bit", a)?;
    let n = bits_arg("first-set-bit", v)?;
    Ok(Value::Fixnum(if n == 0 {
        -1
    } else {
        n.trailing_zeros() as i64
    }))
}

// ── hash functions ──────────────────────────────────────────────────────
//
// The contract that matters: **if `(equal? a b)` then `(equal-hash a)` is
// `(equal-hash b)`**. So `equal-hash` walks exactly what `equal?` recurses
// into -- pairs, vectors, strings, bytevectors, numeric vectors and
// arrays -- and compares everything else by identity, hashing it by
// identity too.
//
// It must also terminate on a cycle, which `equal?` is required to. A
// work budget does that: the walk is deterministic, so two equal
// structures spend the budget the same way and arrive at the same number.

const HASH_BUDGET: usize = 256;

fn mix(h: u64, x: u64) -> u64 {
    // A 64-bit avalanche step; the constants are splitmix64's.
    let mut z = h ^ x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn hash_f64(x: f64) -> u64 {
    // -0.0 and 0.0 are `=` but not `eqv?`, and `equal?` on flonums here
    // compares by value -- so they must hash alike.
    if x == 0.0 { 0 } else { x.to_bits() }
}

fn equal_hash(e: &Engine, v: Value, budget: &mut usize) -> u64 {
    if *budget == 0 {
        return 0;
    }
    *budget -= 1;
    match v {
        Value::Fixnum(n) => mix(1, n as u64),
        Value::Flonum(x) => mix(2, hash_f64(x)),
        Value::Bool(b) => mix(3, b as u64),
        Value::Char(c) => mix(4, c as u64),
        Value::Symbol(s) => mix(5, s.0 as u64),
        Value::Keyword(k) => mix(6, k.0 as u64),
        Value::Primitive(p) => mix(7, p.0 as u64),
        Value::Null => mix(8, 0),
        Value::Unspecified => mix(9, 0),
        Value::Eof => mix(10, 0),
        Value::Undefined => mix(11, 0),
        Value::Obj(r) => match e.obj(r) {
            // **By value, not by address.** Two bignums holding the same
            // integer are `equal?` and `eqv?`, so they must hash alike or
            // every hash table keyed on a large integer silently misses.
            // Tagged `1` like a fixnum, since no bignum equals a fixnum.
            Obj::Bignum(b) => mix(1, b.hash_u64()),
            Obj::Pair(car, cdr) => {
                let h = equal_hash(e, *car, budget);
                mix(mix(12, h), equal_hash(e, *cdr, budget))
            }
            Obj::Str(cs) => {
                let mut h = mix(13, cs.len() as u64);
                for c in cs.iter() {
                    h = mix(h, *c as u64);
                }
                h
            }
            Obj::Vector { items, .. } => {
                let mut h = mix(14, items.len() as u64);
                for x in items.iter() {
                    h = mix(h, equal_hash(e, *x, budget));
                    if *budget == 0 {
                        break;
                    }
                }
                h
            }
            Obj::Bytevector(b) => {
                let mut h = mix(15, b.len() as u64);
                for x in b.iter() {
                    h = mix(h, *x as u64);
                }
                h
            }
            Obj::NumVector(nv) => {
                let mut h = mix(16, nv.len() as u64);
                // The tag is part of it: `#f64(1 2)` and `#f32(1 2)` are
                // not `equal?`, so they need not hash alike -- but they
                // must not be forced to, either.
                h = mix(h, nv.tag() as u64);
                for i in 0..nv.len() {
                    h = match nv.get(i) {
                        Some(Value::Flonum(x)) => mix(h, hash_f64(x)),
                        Some(Value::Fixnum(n)) => mix(h, n as u64),
                        _ => h,
                    };
                }
                h
            }
            Obj::Array { dims, .. } => {
                let mut h = mix(17, dims.len() as u64);
                for d in dims.iter() {
                    h = mix(h, *d as u64);
                }
                let n: usize = dims.iter().product();
                for k in 0..n {
                    match e.array_element(r, k) {
                        Some(x) => h = mix(h, equal_hash(e, x, budget)),
                        None => break,
                    }
                    if *budget == 0 {
                        break;
                    }
                }
                h
            }
            // Everything else `equal?` compares by identity, so its hash
            // is its identity.
            _ => mix(18, r.0 as u64),
        },
    }
}

/// An `eqv?`-respecting hash: by value for the immediates, by identity for
/// everything on the heap. Never walks, so it is cheap and cycle-proof.
fn eqv_hash(v: Value) -> u64 {
    match v {
        Value::Obj(r) => mix(18, r.0 as u64),
        other => {
            let mut budget = 1;
            // The immediates' arms of `equal_hash` need no engine.
            match other {
                Value::Fixnum(n) => mix(1, n as u64),
                Value::Flonum(x) => mix(2, hash_f64(x)),
                Value::Bool(b) => mix(3, b as u64),
                Value::Char(c) => mix(4, c as u64),
                Value::Symbol(s) => mix(5, s.0 as u64),
                Value::Keyword(k) => mix(6, k.0 as u64),
                Value::Primitive(p) => mix(7, p.0 as u64),
                _ => {
                    budget += 1;
                    mix(19, budget as u64)
                }
            }
        }
    }
}

/// Every hash primitive takes an optional bound and answers in
/// `0..bound`, which is what SRFI 69 and SRFI 128 both ask for.
fn bounded(a: &[Value], at: usize, h: u64) -> PResult {
    match a.get(at) {
        None => Ok(Value::Fixnum((h >> 1) as i64)),
        Some(Value::Fixnum(b)) if *b > 0 => Ok(Value::Fixnum((h % *b as u64) as i64)),
        Some(_) => Err(err("a hash bound must be a positive exact integer")),
    }
}

fn p_equal_hash(e: &mut Engine, a: &[Value]) -> PResult {
    let v = *a.first().ok_or_else(|| err("equal-hash: expects a value"))?;
    let mut budget = HASH_BUDGET;
    bounded(a, 1, equal_hash(e, v, &mut budget))
}

fn p_eqv_hash(_e: &mut Engine, a: &[Value]) -> PResult {
    let v = *a.first().ok_or_else(|| err("eqv-hash: expects a value"))?;
    bounded(a, 1, eqv_hash(v))
}

fn p_string_hash(e: &mut Engine, a: &[Value]) -> PResult {
    let v = *a.first().ok_or_else(|| err("string-hash: expects a string"))?;
    let cs = str_chars("string-hash", e, v)?;
    let mut h = mix(13, cs.len() as u64);
    for &c in cs {
        h = mix(h, c as u64);
    }
    bounded(a, 1, h)
}

fn p_string_ci_hash(e: &mut Engine, a: &[Value]) -> PResult {
    let v = *a.first().ok_or_else(|| err("string-ci-hash: expects a string"))?;
    let cs = str_chars("string-ci-hash", e, v)?;
    let folded: String = cs.iter().collect::<String>().to_lowercase();
    let mut h = mix(13, folded.chars().count() as u64);
    for c in folded.chars() {
        h = mix(h, c as u64);
    }
    bounded(a, 1, h)
}

fn p_symbol_hash(e: &mut Engine, a: &[Value]) -> PResult {
    let v = *a.first().ok_or_else(|| err("symbol-hash: expects a symbol"))?;
    let Value::Symbol(s) = v else {
        return Err(err("symbol-hash: expects a symbol"));
    };
    // By the symbol's *name*, so a renamed template identifier hashes with
    // what it resolves to.
    let name = e.interner.sym_name(e.resolve(s)).to_string();
    let mut h = mix(5, name.chars().count() as u64);
    for c in name.chars() {
        h = mix(h, c as u64);
    }
    bounded(a, 1, h)
}

fn p_number_hash(e: &mut Engine, a: &[Value]) -> PResult {
    let v = *a.first().ok_or_else(|| err("number-hash: expects a number"))?;
    let h = match v {
        Value::Fixnum(n) => mix(1, n as u64),
        Value::Flonum(x) => mix(2, hash_f64(x)),
        _ => match as_exact(e, v) {
            // Tagged like a fixnum, because a bignum *is* an exact integer
            // and `hash-table` must not care which one holds a given value.
            // It cannot collide with a fixnum's hash in practice because no
            // bignum is equal to any fixnum.
            Some(b) => mix(1, b.hash_u64()),
            None => return Err(err("number-hash: expects a number")),
        },
    };
    bounded(a, 1, h)
}

// ── homogeneous numeric vectors (SRFI 4) ────────────────────────────────
//
// One set of primitives for every element type, because the vector knows
// its own type: only the constructors and the predicates need to be told
// one. `(srfi 4)`'s per-type names are aliases of these where the
// operation does not care (`f64vector-ref` *is* `numvector-ref`), which
// costs a hot loop nothing over a direct primitive.


fn tag_of(who: &str, e: &Engine, v: Value) -> Result<NumTag, VmError> {
    let Value::Symbol(s) = v else {
        return Err(err(format!("{who}: expects an element-type symbol like 'f64")));
    };
    NumTag::from_name(e.interner.sym_name(s))
        .ok_or_else(|| err(format!("{who}: `{}` is not an element type", e.interner.sym_name(s))))
}

/// An index argument, checked against `len`.
fn index_of(who: &str, v: Value, len: usize) -> Result<usize, VmError> {
    match v {
        Value::Fixnum(n) if n >= 0 && (n as usize) < len => Ok(n as usize),
        Value::Fixnum(n) => Err(err(format!("{who}: index {n} is out of range for a vector of length {len}"))),
        _ => Err(err(format!("{who}: an index must be an exact integer"))),
    }
}

/// An optional `start`/`end` pair, defaulting to the whole vector.
fn bounds(who: &str, a: &[Value], at: usize, len: usize) -> Result<(usize, usize), VmError> {
    let start = match a.get(at) {
        None => 0,
        Some(Value::Fixnum(n)) if *n >= 0 && (*n as usize) <= len => *n as usize,
        Some(_) => return Err(err(format!("{who}: a bad start index"))),
    };
    let end = match a.get(at + 1) {
        None => len,
        Some(Value::Fixnum(n)) if *n >= 0 && (*n as usize) <= len => *n as usize,
        Some(_) => return Err(err(format!("{who}: a bad end index"))),
    };
    if start > end {
        return Err(err(format!("{who}: start {start} is past end {end}")));
    }
    Ok((start, end))
}

/// A homogeneous numeric vector is either an `Obj::NumVector` or, when the
/// elements are octets, R7RS's bytevector: `u8vector` **is** `bytevector`
/// (see `(srfi 4)`), and `NumTag` has no `u8` because of it. So every
/// generic operation below has to take either -- an 8-bit image buffer is
/// exactly the second shape, and `(srfi 160 u8)` would otherwise be the one
/// element type with no operations.
///
/// `Ok(Some(tag))` is a numeric vector of that element type and `Ok(None)`
/// is a bytevector, which is to say `u8`. The heap's `store_ref`,
/// `store_len` and `store_set` already read and write both, for SRFI 63's
/// arrays; all that is needed here is to refuse the stores that are strings
/// or ordinary vectors.
fn numvec_kind(who: &str, e: &Engine, v: Value) -> Result<Option<NumTag>, VmError> {
    if let Value::Obj(r) = v {
        match e.obj(r) {
            Obj::NumVector(nv) => return Ok(Some(nv.tag())),
            Obj::Bytevector(_) => return Ok(None),
            _ => {}
        }
    }
    Err(err(format!("{who}: not a numeric vector: {}", write_str(e, v))))
}

fn nv_len(who: &str, e: &Engine, v: Value) -> Result<usize, VmError> {
    numvec_kind(who, e, v)?;
    Ok(e.store_len(v).expect("a numeric vector has a length"))
}

fn nv_get(e: &Engine, v: Value, i: usize) -> Value {
    e.store_ref(v, i).expect("index checked by the caller")
}

/// The element-type symbol of either representation.
fn nv_tag_name(who: &str, e: &Engine, v: Value) -> Result<&'static str, VmError> {
    Ok(match numvec_kind(who, e, v)? {
        Some(tag) => tag.name(),
        None => "u8",
    })
}

/// `(numvector? x)` -- is it one at all; `(numvector? x 'f64)` -- is it one
/// of that element type.
fn p_numvector_is(e: &mut Engine, a: &[Value]) -> PResult {
    Ok(Value::Bool(match a {
        [v] => numvec_kind("numvector?", e, *v).is_ok(),
        [v, t] => {
            let Value::Symbol(sym) = *t else {
                return Err(err("numvector?: expects an element-type symbol like 'f64"));
            };
            let want = e.interner.sym_name(sym).to_string();
            match numvec_kind("numvector?", e, *v) {
                Ok(Some(tag)) => tag.name() == want,
                Ok(None) => want == "u8",
                Err(_) => false,
            }
        }
        _ => return Err(err("numvector?: expects a value and an optional element type")),
    }))
}

fn p_numvector_tag(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("numvector-tag", a)?;
    let name = nv_tag_name("numvector-tag", e, v)?;
    Ok(e.sym(name))
}

/// `(make-numvector 'f64 n [fill])`
fn p_make_numvector(e: &mut Engine, a: &[Value]) -> PResult {
    let (t, n) = match a {
        [t, Value::Fixnum(n), ..] if *n >= 0 => (*t, *n as usize),
        _ => return Err(err("make-numvector: expects an element type and a non-negative length")),
    };
    // `u8` is the bytevector, so it is built rather than tagged.
    if let Value::Symbol(sym) = t
        && e.interner.sym_name(sym) == "u8"
    {
        let fill = match a.get(2) {
            None => 0u8,
            Some(Value::Fixnum(x)) if (0..=255).contains(x) => *x as u8,
            Some(_) => return Err(err("make-numvector: a u8vector holds octets")),
        };
        return Ok(e.bytevector(vec![fill; n]));
    }
    let tag = tag_of("make-numvector", e, t)?;
    let fill = a.get(2).copied().unwrap_or(if tag.is_float() {
        Value::Flonum(0.0)
    } else {
        Value::Fixnum(0)
    });
    let v = NumVec::make(tag, n, fill).map_err(err)?;
    Ok(e.numvector(v))
}

fn p_numvector_length(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("numvector-length", a)?;
    Ok(Value::Fixnum(nv_len("numvector-length", e, v)? as i64))
}

fn p_numvector_ref(e: &mut Engine, a: &[Value]) -> PResult {
    let [v, i] = a else {
        return Err(err("numvector-ref: expects a vector and an index"));
    };
    let len = nv_len("numvector-ref", e, *v)?;
    let i = index_of("numvector-ref", *i, len)?;
    Ok(nv_get(e, *v, i))
}

fn p_numvector_set(e: &mut Engine, a: &[Value]) -> PResult {
    let [v, i, x] = a else {
        return Err(err("numvector-set!: expects a vector, an index and a number"));
    };
    let len = nv_len("numvector-set!", e, *v)?;
    let i = index_of("numvector-set!", *i, len)?;
    e.store_set(*v, i, *x).map(|()| Value::Unspecified).map_err(err)
}

fn p_numvector_copy(e: &mut Engine, a: &[Value]) -> PResult {
    let v = *a.first().ok_or_else(|| err("numvector-copy: expects a vector"))?;
    let len = nv_len("numvector-copy", e, v)?;
    let (start, end) = bounds("numvector-copy", a, 1, len)?;
    match v {
        Value::Obj(r) => match e.obj(r) {
            Obj::NumVector(nv) => {
                let out = nv.slice(start, end);
                Ok(e.numvector(out))
            }
            Obj::Bytevector(b) => {
                let out = b[start..end].to_vec();
                Ok(e.bytevector(out))
            }
            _ => unreachable!("checked"),
        },
        _ => unreachable!("checked"),
    }
}

/// `(numvector-copy! to at from [start end])`
fn p_numvector_copy_into(e: &mut Engine, a: &[Value]) -> PResult {
    let (to, at, from) = match a {
        [to, Value::Fixnum(at), from, ..] if *at >= 0 => (*to, *at as usize, *from),
        _ => return Err(err("numvector-copy!: expects a target, an index and a source")),
    };
    let src_len = nv_len("numvector-copy!", e, from)?;
    let (start, end) = bounds("numvector-copy!", a, 3, src_len)?;
    let dst_len = nv_len("numvector-copy!", e, to)?;
    let n = end - start;
    if at + n > dst_len {
        return Err(err(format!(
            "numvector-copy!: {n} elements at {at} do not fit a vector of length {dst_len}"
        )));
    }
    // Read the source out first: the target may be the same vector.
    let taken: Vec<Value> = (start..end).map(|i| nv_get(e, from, i)).collect();
    for (k, x) in taken.into_iter().enumerate() {
        e.store_set(to, at + k, x).map_err(err)?;
    }
    Ok(Value::Unspecified)
}

fn p_numvector_to_list(e: &mut Engine, a: &[Value]) -> PResult {
    let v = *a.first().ok_or_else(|| err("numvector->list: expects a vector"))?;
    let len = nv_len("numvector->list", e, v)?;
    let (start, end) = bounds("numvector->list", a, 1, len)?;
    let items: Vec<Value> = (start..end).map(|i| nv_get(e, v, i)).collect();
    Ok(e.list(&items))
}

/// `(list->numvector 'f64 '(1 2 3))`
fn p_list_to_numvector(e: &mut Engine, a: &[Value]) -> PResult {
    let [t, lst] = a else {
        return Err(err("list->numvector: expects an element type and a list"));
    };
    let u8_wanted = matches!(*t, Value::Symbol(sym) if e.interner.sym_name(sym) == "u8");
    let tag = if u8_wanted {
        NumTag::F64 // unused; the u8 case builds a bytevector below
    } else {
        tag_of("list->numvector", e, *t)?
    };
    let mut items = Vec::new();
    let mut cur = *lst;
    loop {
        match cur {
            Value::Null => break,
            Value::Obj(r) => match *e.obj(r) {
                Obj::Pair(car, cdr) => {
                    items.push(car);
                    cur = cdr;
                    if items.len() > e.obj_count() {
                        return Err(err("list->numvector: a circular list"));
                    }
                }
                _ => return Err(err("list->numvector: an improper list")),
            },
            _ => return Err(err("list->numvector: an improper list")),
        }
    }
    if u8_wanted {
        let mut bytes = Vec::with_capacity(items.len());
        for x in items {
            match x {
                Value::Fixnum(n) if (0..=255).contains(&n) => bytes.push(n as u8),
                _ => return Err(err("list->numvector: a u8vector holds octets")),
            }
        }
        return Ok(e.bytevector(bytes));
    }
    let mut v = NumVec::make(tag, items.len(), Value::Fixnum(0)).map_err(err)?;
    for (i, x) in items.into_iter().enumerate() {
        v.set(i, x).map_err(err)?;
    }
    Ok(e.numvector(v))
}

/// `(numvector-fill! v x [start end])`
fn p_numvector_fill(e: &mut Engine, a: &[Value]) -> PResult {
    let (v, x) = match a {
        [v, x, ..] => (*v, *x),
        _ => return Err(err("numvector-fill!: expects a vector and a number")),
    };
    let len = nv_len("numvector-fill!", e, v)?;
    let (start, end) = bounds("numvector-fill!", a, 2, len)?;
    for i in start..end {
        e.store_set(v, i, x).map_err(err)?;
    }
    Ok(Value::Unspecified)
}

// ── arrays (SRFI 63) ────────────────────────────────────────────────────
//
// An array is a view: dimensions, a stride per dimension, an offset, and a
// store. The index arithmetic is here rather than in Scheme because an
// image is read a million times and built once.

struct ArrayParts {
    dims: Rc<Vec<usize>>,
    strides: Rc<Vec<isize>>,
    offset: usize,
    store: Value,
}

fn array_parts(who: &str, e: &Engine, v: Value) -> Result<ArrayParts, VmError> {
    match v {
        Value::Obj(r) => match e.obj(r) {
            Obj::Array { dims, strides, offset, store } => Ok(ArrayParts {
                dims: Rc::clone(dims),
                strides: Rc::clone(strides),
                offset: *offset,
                store: *store,
            }),
            _ => Err(err(format!("{who}: not an array: {}", write_str(e, v)))),
        },
        _ => Err(err(format!("{who}: not an array: {}", write_str(e, v)))),
    }
}

/// The store index for the given subscripts, or an error naming which one
/// was out of range.
fn subscript(who: &str, p: &ArrayParts, subs: &[Value]) -> Result<usize, VmError> {
    if subs.len() != p.dims.len() {
        return Err(err(format!(
            "{who}: this array has rank {}, but {} {} given",
            p.dims.len(),
            subs.len(),
            if subs.len() == 1 { "subscript was" } else { "subscripts were" }
        )));
    }
    let mut at = p.offset as isize;
    for (i, s) in subs.iter().enumerate() {
        let Value::Fixnum(n) = s else {
            return Err(err(format!("{who}: a subscript must be an exact integer")));
        };
        if *n < 0 || *n as usize >= p.dims[i] {
            return Err(err(format!(
                "{who}: subscript {n} is out of range for dimension {i} of {}",
                p.dims[i]
            )));
        }
        at += p.strides[i] * *n as isize;
    }
    if at < 0 {
        return Err(err(format!("{who}: the subscripts fall outside the store")));
    }
    Ok(at as usize)
}

fn p_array_is(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("array?", a)?;
    Ok(Value::Bool(
        matches!(v, Value::Obj(r) if matches!(e.obj(r), Obj::Array { .. })),
    ))
}

fn p_array_rank(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("array-rank", a)?;
    // SRFI 63: everything else has rank 0, so this does not refuse.
    match v {
        Value::Obj(r) => match e.obj(r) {
            Obj::Array { dims, .. } => Ok(Value::Fixnum(dims.len() as i64)),
            _ => Ok(Value::Fixnum(0)),
        },
        _ => Ok(Value::Fixnum(0)),
    }
}

fn p_array_dimensions(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("array-dimensions", a)?;
    let p = array_parts("array-dimensions", e, v)?;
    let items: Vec<Value> = p.dims.iter().map(|d| Value::Fixnum(*d as i64)).collect();
    Ok(e.list(&items))
}

fn p_array_in_bounds(e: &mut Engine, a: &[Value]) -> PResult {
    let Some((v, subs)) = a.split_first() else {
        return Err(err("array-in-bounds?: expects an array and subscripts"));
    };
    let p = array_parts("array-in-bounds?", e, *v)?;
    Ok(Value::Bool(subscript("array-in-bounds?", &p, subs).is_ok()))
}

fn p_array_ref(e: &mut Engine, a: &[Value]) -> PResult {
    let Some((v, subs)) = a.split_first() else {
        return Err(err("array-ref: expects an array and subscripts"));
    };
    let p = array_parts("array-ref", e, *v)?;
    let at = subscript("array-ref", &p, subs)?;
    e.store_ref(p.store, at)
        .ok_or_else(|| err(format!("array-ref: the store has no element {at}")))
}

/// `(%array-set! array value subscript …)` -- the value comes second, which
/// is SRFI 63's order (and SLIB's), not SRFI 25's.
fn p_array_set(e: &mut Engine, a: &[Value]) -> PResult {
    let [v, x, subs @ ..] = a else {
        return Err(err("array-set!: expects an array, a value and subscripts"));
    };
    let p = array_parts("array-set!", e, *v)?;
    let at = subscript("array-set!", &p, subs)?;
    e.store_set(p.store, at, *x)
        .map(|()| Value::Unspecified)
        .map_err(|m| err(format!("array-set!: {m}")))
}

fn dims_of(who: &str, e: &Engine, v: Value) -> Result<Vec<usize>, VmError> {
    let mut out = Vec::new();
    let mut cur = v;
    loop {
        match cur {
            Value::Null => break,
            Value::Obj(r) => match *e.obj(r) {
                Obj::Pair(car, cdr) => {
                    match car {
                        Value::Fixnum(n) if n >= 0 => out.push(n as usize),
                        _ => return Err(err(format!("{who}: a dimension must be a non-negative integer"))),
                    }
                    cur = cdr;
                }
                _ => return Err(err(format!("{who}: the dimensions must be a list"))),
            },
            _ => return Err(err(format!("{who}: the dimensions must be a list"))),
        }
    }
    Ok(out)
}

/// `(%make-array store '(d1 d2 …))` -- row-major over the whole store.
fn p_make_array(e: &mut Engine, a: &[Value]) -> PResult {
    let [store, dims] = a else {
        return Err(err("%make-array: expects a store and a dimension list"));
    };
    let dims = dims_of("%make-array", e, *dims)?;
    let want: usize = dims.iter().product();
    let have = e
        .store_len(*store)
        .ok_or_else(|| err("%make-array: not a usable array store"))?;
    if have < want {
        return Err(err(format!(
            "%make-array: a store of {have} cannot hold {want} elements"
        )));
    }
    Ok(e.array(*store, dims))
}

/// `(%make-array-view store '(d …) '(s …) offset)` -- what
/// `make-shared-array` builds once it has solved its mapper.
fn p_make_array_view(e: &mut Engine, a: &[Value]) -> PResult {
    let [store, dims, strides, offset] = a else {
        return Err(err("%make-array-view: expects a store, dimensions, strides and an offset"));
    };
    let dims = dims_of("%make-array-view", e, *dims)?;
    let mut st = Vec::new();
    let mut cur = *strides;
    loop {
        match cur {
            Value::Null => break,
            Value::Obj(r) => match *e.obj(r) {
                Obj::Pair(Value::Fixnum(n), cdr) => {
                    st.push(n as isize);
                    cur = cdr;
                }
                _ => return Err(err("%make-array-view: a stride must be an exact integer")),
            },
            _ => return Err(err("%make-array-view: the strides must be a list")),
        }
    }
    let Value::Fixnum(off) = offset else {
        return Err(err("%make-array-view: the offset must be an exact integer"));
    };
    if *off < 0 {
        return Err(err("%make-array-view: a negative offset"));
    }
    if st.len() != dims.len() {
        return Err(err("%make-array-view: one stride per dimension"));
    }
    if e.store_len(*store).is_none() {
        return Err(err("%make-array-view: not a usable array store"));
    }
    // Every corner must land inside the store, so a bad mapper is caught
    // here rather than at some later read.
    let have = e.store_len(*store).expect("checked");
    let n: usize = dims.iter().product();
    for k in 0..n {
        match crate::heap::flat_index(&dims, &st, *off as usize, k) {
            Some(at) if at < have => {}
            _ => {
                return Err(err(
                    "%make-array-view: these dimensions and strides reach outside the store",
                ));
            }
        }
    }
    Ok(e.array_view(*store, dims, st, *off as usize))
}

fn p_array_store(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("%array-store", a)?;
    Ok(array_parts("%array-store", e, v)?.store)
}

fn p_array_strides(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("%array-strides", a)?;
    let p = array_parts("%array-strides", e, v)?;
    let items: Vec<Value> = p.strides.iter().map(|s| Value::Fixnum(*s as i64)).collect();
    Ok(e.list(&items))
}

fn p_array_offset(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("%array-offset", a)?;
    Ok(Value::Fixnum(array_parts("%array-offset", e, v)?.offset as i64))
}

// ── records ─────────────────────────────────────────────────────────────
//
// A record is its own heap type, so it is disjoint from every other one
// (R7RS §5.5) -- `vector?` is false of one, and two distinct records with
// equal fields are not `equal?`. The prelude's `define-record-type` builds
// the descriptor and the accessors on top of these five.
//
// A field is found by scanning the type's name list, as the prelude's
// version did; the list is a handful of interned symbols and the scan is
// now Rust rather than Scheme.

fn record_type_parts(e: &Engine, t: Value) -> Option<(SymId, Rc<Vec<SymId>>)> {
    let Value::Obj(r) = t else { return None };
    match e.obj(r) {
        Obj::RecordType { name, fields } => Some((*name, Rc::clone(fields))),
        _ => None,
    }
}

// ---- record printers (S42) ------------------------------------------------
//
// `set-record-type-printer!` is the prelude's: a printer is Scheme, and the
// printer in writer.rs cannot call Scheme. So `write`, `display` and the
// host's `pretty` find the records a value holds whose types have printers
// (`%records-in`), run each printer into a string port, hand the texts to
// the engine (`%set-record-views!`), print, and clear them.

/// The items of the proper list V, or an error naming WHO.
fn list_items(e: &Engine, who: &str, mut v: Value) -> Result<Vec<Value>, VmError> {
    let mut out = Vec::new();
    loop {
        match v {
            Value::Null => return Ok(out),
            Value::Obj(r) => match *e.obj(r) {
                Obj::Pair(car, cdr) => {
                    out.push(car);
                    v = cdr;
                }
                _ => return Err(err(format!("{who}: not a proper list"))),
            },
            _ => return Err(err(format!("{who}: not a proper list"))),
        }
    }
}

/// `(%records-in x types)` => `((record . type) …)`: each record `write`
/// would reach in X whose type is in the list TYPES, once.
fn p_records_in(e: &mut Engine, a: &[Value]) -> PResult {
    let [x, types] = a else {
        return Err(err("%records-in: expects a value and a list of record types"));
    };
    let types = list_items(e, "%records-in", *types)?;
    let found = crate::writer::records_in(e, *x, &types);
    let pairs: Vec<Value> = found.into_iter().map(|(r, t)| e.cons(r, t)).collect();
    Ok(e.list(&pairs))
}

/// `(%set-record-views! ((record . text) …))`: what those records print as
/// until the next call; `'()` clears it.
fn p_set_record_views(e: &mut Engine, a: &[Value]) -> PResult {
    let [alist] = a else {
        return Err(err("%set-record-views!: expects an association list"));
    };
    let mut views = Vec::new();
    for entry in list_items(e, "%set-record-views!", *alist)? {
        let Value::Obj(p) = entry else {
            return Err(err("%set-record-views!: each entry is (record . text)"));
        };
        let Obj::Pair(Value::Obj(r), text) = *e.obj(p) else {
            return Err(err("%set-record-views!: each entry is (record . text)"));
        };
        let text: String = str_chars("%set-record-views!", e, text)?.iter().collect();
        views.push((r, text));
    }
    e.record_views.clear();
    e.record_views.extend(views);
    Ok(Value::Unspecified)
}

/// `(%record-type 'name '(field …))`
fn p_record_type(e: &mut Engine, a: &[Value]) -> PResult {
    let [Value::Symbol(name), fields] = a else {
        return Err(err("%record-type: expects a name and a list of field names"));
    };
    let mut names = Vec::new();
    let mut cur = *fields;
    while let Value::Obj(r) = cur {
        let Obj::Pair(car, cdr) = *e.obj(r) else {
            return Err(err("%record-type: the field list is improper"));
        };
        match car {
            Value::Symbol(s) => names.push(s),
            _ => return Err(err("%record-type: a field name must be a symbol")),
        }
        cur = cdr;
    }
    Ok(e.record_type(*name, names))
}

/// `(%record-make type '((field . value) …))` -- the constructor names a
/// subset of the fields in any order, so values arrive by name.
///
/// A field the constructor did not name is **`#f`**. R7RS says only that
/// it is unspecified, and `#<unspecified>` would be the more literal
/// reading, but plan §4 already decided that an absent value in this
/// language is `#f` -- so that a supplied-check is `(if field …)` -- and a
/// record field is the same question as an optional argument.
fn p_record_make(e: &mut Engine, a: &[Value]) -> PResult {
    let [t, vals] = a else {
        return Err(err("%record-make: expects a type and an alist"));
    };
    let Some((_, fields)) = record_type_parts(e, *t) else {
        return Err(err("%record-make: not a record type"));
    };
    // The alist, as (name, value) pairs.
    let mut given: Vec<(SymId, Value)> = Vec::new();
    let mut cur = *vals;
    while let Value::Obj(r) = cur {
        let Obj::Pair(car, cdr) = *e.obj(r) else {
            return Err(err("%record-make: the alist is improper"));
        };
        if let Value::Obj(pr) = car
            && let Obj::Pair(Value::Symbol(k), v) = *e.obj(pr)
        {
            given.push((k, v));
        }
        cur = cdr;
    }
    let values = fields
        .iter()
        .map(|f| {
            given
                .iter()
                .find(|(k, _)| k == f)
                .map(|(_, v)| *v)
                .unwrap_or(Value::Bool(false))
        })
        .collect();
    Ok(e.record(*t, values))
}

fn is_instance(e: &Engine, o: Value, t: Value) -> bool {
    let Value::Obj(r) = o else { return false };
    match e.obj(r) {
        Obj::Record { rtype, .. } => match (rtype, t) {
            (Value::Obj(a), Value::Obj(b)) => *a == b,
            _ => false,
        },
        _ => false,
    }
}

fn p_record_is(e: &mut Engine, a: &[Value]) -> PResult {
    let [o, t] = a else {
        return Err(err("%record-is?: expects an object and a type"));
    };
    Ok(Value::Bool(is_instance(e, *o, *t)))
}

/// The index of `name` in the type's field list.
fn field_index(e: &Engine, t: Value, name: Value) -> Result<usize, VmError> {
    let Some((tname, fields)) = record_type_parts(e, t) else {
        return Err(err("not a record type"));
    };
    let Value::Symbol(f) = name else {
        return Err(err("a field name must be a symbol"));
    };
    fields.iter().position(|x| *x == f).ok_or_else(|| {
        err(format!(
            "{} has no field {}",
            e.interner.sym_name(tname),
            e.interner.sym_name(f)
        ))
    })
}

fn p_record_get(e: &mut Engine, a: &[Value]) -> PResult {
    let [o, t, f] = a else {
        return Err(err("%record-get: expects an object, a type and a field"));
    };
    let i = field_index(e, *t, *f)?;
    if !is_instance(e, *o, *t) {
        let (tname, _) = record_type_parts(e, *t).expect("checked by field_index");
        return Err(err(format!(
            "{}: not a {}: {}",
            e.interner.sym_name(match f { Value::Symbol(s) => *s, _ => tname }),
            e.interner.sym_name(tname),
            write_str(e, *o)
        )));
    }
    let Value::Obj(r) = *o else { unreachable!("checked") };
    match e.obj(r) {
        Obj::Record { fields, .. } => Ok(fields[i]),
        _ => unreachable!("checked"),
    }
}

fn p_record_put(e: &mut Engine, a: &[Value]) -> PResult {
    let [o, t, f, v] = a else {
        return Err(err("%record-put!: expects an object, a type, a field and a value"));
    };
    let i = field_index(e, *t, *f)?;
    if !is_instance(e, *o, *t) {
        let (tname, _) = record_type_parts(e, *t).expect("checked by field_index");
        return Err(err(format!(
            "not a {}: {}",
            e.interner.sym_name(tname),
            write_str(e, *o)
        )));
    }
    let Value::Obj(r) = *o else { unreachable!("checked") };
    match e.obj_mut(r) {
        Obj::Record { fields, .. } => {
            fields[i] = *v;
            Ok(Value::Unspecified)
        }
        _ => unreachable!("checked"),
    }
}

fn stdin_port(e: &mut Engine, _a: &[Value]) -> PResult {
    Ok(e.port(PortKind::Stdin))
}

fn eof_object(_e: &mut Engine, a: &[Value]) -> PResult {
    if !a.is_empty() {
        return Err(err("eof-object: takes no arguments"));
    }
    Ok(Value::Eof)
}

fn is_eof_object(_e: &mut Engine, a: &[Value]) -> PResult {
    Ok(Value::Bool(matches!(one("eof-object?", a)?, Value::Eof)))
}

fn port_pred(who: &'static str, e: &Engine, a: &[Value], f: fn(&PortKind) -> bool) -> PResult {
    let v = one(who, a)?;
    Ok(Value::Bool(match v {
        Value::Obj(r) => match e.obj(r) {
            Obj::Port { kind, .. } => f(kind),
            _ => false,
        },
        _ => false,
    }))
}

fn is_port(e: &mut Engine, a: &[Value]) -> PResult {
    port_pred("port?", e, a, |_| true)
}
fn is_input_port(e: &mut Engine, a: &[Value]) -> PResult {
    port_pred("input-port?", e, a, PortKind::is_input)
}
fn is_output_port(e: &mut Engine, a: &[Value]) -> PResult {
    port_pred("output-port?", e, a, |k| !k.is_input())
}
fn is_textual_port(e: &mut Engine, a: &[Value]) -> PResult {
    port_pred("textual-port?", e, a, |k| !k.is_binary())
}
fn is_binary_port(e: &mut Engine, a: &[Value]) -> PResult {
    port_pred("binary-port?", e, a, PortKind::is_binary)
}

fn port_open(who: &'static str, e: &Engine, a: &[Value], input: bool) -> PResult {
    let v = one(who, a)?;
    Ok(Value::Bool(match v {
        Value::Obj(r) => match e.obj(r) {
            Obj::Port { kind, open } => *open && (kind.is_input() == input),
            _ => false,
        },
        _ => false,
    }))
}

fn is_input_port_open(e: &mut Engine, a: &[Value]) -> PResult {
    port_open("input-port-open?", e, a, true)
}
fn is_output_port_open(e: &mut Engine, a: &[Value]) -> PResult {
    port_open("output-port-open?", e, a, false)
}

fn close_port(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("close-port", a)?;
    let r = port_ref("close-port", e, v)?;
    flush_file(e, r)?;
    if let Obj::Port { open, .. } = e.obj_mut(r) {
        *open = false;
    }
    Ok(Value::Unspecified)
}

/// A file output port buffers in memory and reaches the file on flush and
/// on close -- the same moments a C `FILE` would, so a port that is never
/// closed is a script bug here as it is there.
fn flush_file(e: &mut Engine, r: crate::value::ObjRef) -> Result<(), VmError> {
    let Obj::Port { kind: PortKind::FileOut { path, buf }, open: true } = e.obj_mut(r) else {
        return Ok(());
    };
    if buf.is_empty() {
        return Ok(());
    }
    use std::io::Write;
    let result = std::fs::OpenOptions::new()
        .append(true)
        .open(&*path)
        .and_then(|mut f| f.write_all(buf.as_bytes()));
    let path = path.clone();
    buf.clear();
    result.map_err(|io| file_err(e, &format!("write: {path}: {io}")))
}

/// `char-ready?` is true for a string port: the characters are already here.
fn is_char_ready(e: &mut Engine, a: &[Value]) -> PResult {
    port_pred("char-ready?", e, a, |k| {
        matches!(k, PortKind::StringIn { .. })
    })
}

/// `u8-ready?`, the binary counterpart: the bytes are already here too.
fn is_u8_ready(e: &mut Engine, a: &[Value]) -> PResult {
    port_pred("u8-ready?", e, a, |k| {
        matches!(k, PortKind::BytesIn { .. })
    })
}

// ---- binary ports ------------------------------------------------------
//
// R7RS keeps textual and binary ports apart on purpose, so these do not
// share an implementation with the string ports: `read-char` on a binary
// port is an error rather than a reinterpretation of the bytes.

fn open_input_bytevector(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("open-input-bytevector", a)?;
    let bytes = bytes_of("open-input-bytevector", e, v)?;
    Ok(e.port(PortKind::BytesIn { bytes, pos: 0 }))
}

fn open_output_bytevector(e: &mut Engine, a: &[Value]) -> PResult {
    if !a.is_empty() {
        return Err(err("open-output-bytevector: expects no arguments"));
    }
    Ok(e.port(PortKind::BytesOut(Vec::new())))
}

fn get_output_bytevector(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("get-output-bytevector", a)?;
    let r = port_ref("get-output-bytevector", e, v)?;
    match e.obj(r) {
        Obj::Port {
            kind: PortKind::BytesOut(bytes),
            ..
        } => {
            let bytes = bytes.clone();
            Ok(e.bytevector(bytes))
        }
        _ => Err(err("get-output-bytevector: not a bytevector output port")),
    }
}

/// The byte at the cursor, advancing it unless `peek`.
fn take_u8(who: &'static str, e: &mut Engine, a: &[Value], peek: bool) -> PResult {
    let v = match a {
        [] => return Err(err(format!("{who}: expects a port"))),
        [p] => *p,
        _ => return Err(err(format!("{who}: expects one port"))),
    };
    let r = port_ref(who, e, v)?;
    match e.obj_mut(r) {
        Obj::Port {
            kind: PortKind::BytesIn { bytes, pos },
            open,
        } => {
            if !*open {
                return Err(err(format!("{who}: the port is closed")));
            }
            match bytes.get(*pos) {
                None => Ok(Value::Eof),
                Some(&b) => {
                    if !peek {
                        *pos += 1;
                    }
                    Ok(Value::Fixnum(b as i64))
                }
            }
        }
        _ => Err(err(format!("{who}: not a binary input port"))),
    }
}

fn read_u8(e: &mut Engine, a: &[Value]) -> PResult {
    take_u8("read-u8", e, a, false)
}

fn peek_u8(e: &mut Engine, a: &[Value]) -> PResult {
    take_u8("peek-u8", e, a, true)
}

fn write_u8(e: &mut Engine, a: &[Value]) -> PResult {
    let (byte, port) = match a {
        [Value::Fixnum(b), p] if (0..=255).contains(b) => (*b as u8, *p),
        [Value::Fixnum(_), _] => return Err(err("write-u8: a byte is 0..255")),
        _ => return Err(err("write-u8: expects a byte and a port")),
    };
    let r = port_ref("write-u8", e, port)?;
    match e.obj_mut(r) {
        Obj::Port {
            kind: PortKind::BytesOut(bytes),
            open,
        } => {
            if !*open {
                return Err(err("write-u8: the port is closed"));
            }
            bytes.push(byte);
            Ok(Value::Unspecified)
        }
        _ => Err(err("write-u8: not a binary output port")),
    }
}

/// `(read-bytevector k port)` -> a bytevector of up to k bytes, or eof.
///
/// R7RS: eof **only** when no bytes are available at all. A short read near
/// the end returns what there was, which is the distinction a caller loops
/// on.
fn read_bytevector(e: &mut Engine, a: &[Value]) -> PResult {
    let (k, port) = match a {
        [Value::Fixnum(k), p] if *k >= 0 => (*k as usize, *p),
        _ => return Err(err("read-bytevector: expects a count and a port")),
    };
    let r = port_ref("read-bytevector", e, port)?;
    let got = match e.obj_mut(r) {
        Obj::Port {
            kind: PortKind::BytesIn { bytes, pos },
            open,
        } => {
            if !*open {
                return Err(err("read-bytevector: the port is closed"));
            }
            if *pos >= bytes.len() && k > 0 {
                return Ok(Value::Eof);
            }
            let end = (*pos + k).min(bytes.len());
            let out = bytes[*pos..end].to_vec();
            *pos = end;
            out
        }
        _ => return Err(err("read-bytevector: not a binary input port")),
    };
    Ok(e.bytevector(got))
}

/// `(read-bytevector! bv port [start [end]])` -> how many bytes landed, or
/// eof.
fn read_bytevector_into(e: &mut Engine, a: &[Value]) -> PResult {
    let (target, port) = match a {
        [t, p, ..] => (*t, *p),
        _ => return Err(err("read-bytevector!: expects a bytevector and a port")),
    };
    let tr = match target {
        Value::Obj(r) if matches!(e.obj(r), Obj::Bytevector(_)) => r,
        _ => return Err(err("read-bytevector!: expects a bytevector")),
    };
    let len = match e.obj(tr) {
        Obj::Bytevector(b) => b.len(),
        _ => unreachable!("checked"),
    };
    let (start, end) = range_of("read-bytevector!", a, 2, len)?;
    let r = port_ref("read-bytevector!", e, port)?;
    let got = match e.obj_mut(r) {
        Obj::Port {
            kind: PortKind::BytesIn { bytes, pos },
            open,
        } => {
            if !*open {
                return Err(err("read-bytevector!: the port is closed"));
            }
            if *pos >= bytes.len() && end > start {
                return Ok(Value::Eof);
            }
            let take = (end - start).min(bytes.len() - *pos);
            let out = bytes[*pos..*pos + take].to_vec();
            *pos += take;
            out
        }
        _ => return Err(err("read-bytevector!: not a binary input port")),
    };
    let n = got.len();
    if let Obj::Bytevector(b) = e.obj_mut(tr) {
        b[start..start + n].copy_from_slice(&got);
    }
    Ok(Value::Fixnum(n as i64))
}

/// `(write-bytevector bv port [start [end]])`.
fn write_bytevector(e: &mut Engine, a: &[Value]) -> PResult {
    let (src, port) = match a {
        [s, p, ..] => (*s, *p),
        _ => return Err(err("write-bytevector: expects a bytevector and a port")),
    };
    let all = bytes_of("write-bytevector", e, src)?;
    let (start, end) = range_of("write-bytevector", a, 2, all.len())?;
    let r = port_ref("write-bytevector", e, port)?;
    match e.obj_mut(r) {
        Obj::Port {
            kind: PortKind::BytesOut(bytes),
            open,
        } => {
            if !*open {
                return Err(err("write-bytevector: the port is closed"));
            }
            bytes.extend_from_slice(&all[start..end]);
            Ok(Value::Unspecified)
        }
        _ => Err(err("write-bytevector: not a binary output port")),
    }
}

/// `flush-output-port`. Nothing in memory needs flushing, and stdout is
/// already line-buffered through Rust, so this is a real no-op rather than a
/// stub -- but it has to EXIST, because portable code calls it.
fn flush_output_port(e: &mut Engine, a: &[Value]) -> PResult {
    match a {
        [] => {}
        [p] => {
            let r = port_ref("flush-output-port", e, *p)?;
            flush_file(e, r)?;
        }
        _ => return Err(err("flush-output-port: expects an optional port")),
    }
    use std::io::Write;
    let _ = std::io::stdout().flush();
    Ok(Value::Unspecified)
}


// ── the cheap tail ───────────────────────────────────────────────────────
//
// Thirty-odd procedures the R7RS suite named, with no design in any of them.
// Picked from the measured failure list rather than from the spec's table of
// contents, which is why `sort` and `get-in` are still absent: nothing asked
// for them.
//
// Two things deliberately NOT here. `make-rectangular` and friends are
// `(scheme complex)`, a whole tower §2.3 does not claim -- 23 assertions, and
// they belong in the explained remainder. `let-syntax` needs a macro alias to
// carry its own environment, which syntax.rs explicitly deferred.


/// Optional `start`/`end`, which R7RS allows on most sequence procedures --
/// several suite failures were only this.
fn range_of(who: &str, a: &[Value], at: usize, len: usize) -> Result<(usize, usize), VmError> {
    let start = match a.get(at) {
        Some(Value::Fixnum(n)) if *n >= 0 => *n as usize,
        None => 0,
        _ => return Err(err(format!("{who}: start must be a non-negative exact integer"))),
    };
    let end = match a.get(at + 1) {
        Some(Value::Fixnum(n)) if *n >= 0 => *n as usize,
        None => len,
        _ => return Err(err(format!("{who}: end must be a non-negative exact integer"))),
    };
    if end > len || start > end {
        return Err(err(format!("{who}: range {start}..{end} is out of bounds for {len}")));
    }
    Ok((start, end))
}

fn p_is_real(e: &mut Engine, a: &[Value]) -> PResult {
    Ok(Value::Bool(as_f64(e, one("real?", a)?).is_some()))
}

/// Without `ratios` every number is either an exact integer or a flonum, so
/// `rational?` is true of anything finite -- and saying that plainly is
/// better than pretending there is a rational type.
fn p_is_rational(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("rational?", a)?;
    Ok(Value::Bool(match as_f64(e, v) {
        Some(x) => x.is_finite(),
        None => false,
    }))
}

fn p_is_integer(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("integer?", a)?;
    Ok(Value::Bool(match v {
        Value::Fixnum(_) => true,
        Value::Flonum(x) => x.fract() == 0.0 && x.is_finite(),
        _ => is_exact_int(e, v),
    }))
}

fn p_is_inexact(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("inexact?", a)?;
    want_number("inexact?", v, e)?;
    Ok(Value::Bool(matches!(v, Value::Flonum(_))))
}

fn p_is_finite(e: &mut Engine, a: &[Value]) -> PResult {
    num_pred("finite?", e, a, |x| x.is_finite())
}

fn p_is_infinite(e: &mut Engine, a: &[Value]) -> PResult {
    num_pred("infinite?", e, a, |x| x.is_infinite())
}

/// `exact` of an integral flonum is the integer; of anything else it would
/// need a rational, which §2.3 does not claim, so it says so.
fn p_exact(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("exact", a)?;
    want_number("exact", v, e)?;
    match v {
        _ if is_exact_int(e, v) => Ok(v),
        // Any integral flonum now has an exact counterpart, however large:
        // 1e30 is exactly an integer and exactly representable as one.
        Value::Flonum(x) if x.fract() == 0.0 && x.is_finite() => {
            match BigInt::from_f64(x) {
                Some(b) => norm(e, "exact", b),
                None => Err(err(format!("exact: {x} has no exact value"))),
            }
        }
        _ => Err(err(format!(
            "exact: {} would need an exact rational (the `ratios` feature is absent)",
            write_str(e, v)
        ))),
    }
}

fn p_square(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("square", a)?;
    want_number("square", v, e)?;
    match v {
        Value::Fixnum(n) => match n.checked_mul(n) {
            Some(m) => Ok(Value::Fixnum(m)),
            None => {
                let b = BigInt::from_i64(n);
                norm(e, "square", b.mul(&b))
            }
        },
        _ if is_exact_int(e, v) => {
            let b = as_exact(e, v).expect("exact");
            if b.bit_len().saturating_mul(2) > MAX_EXACT_BITS {
                return Err(too_big("square"));
            }
            norm(e, "square", b.mul(&b))
        }
        _ => {
            let x = as_f64(e, v).expect("checked");
            Ok(Value::Flonum(x * x))
        }
    }
}

fn p_gcd(e: &mut Engine, a: &[Value]) -> PResult {
    if a.iter().any(|&v| !matches!(v, Value::Fixnum(_)))
        && a.iter().all(|&v| is_exact_int(e, v))
    {
        let mut g = BigInt::zero();
        for &v in a {
            g = g.gcd(&as_exact(e, v).expect("exact"));
        }
        return norm(e, "gcd", g);
    }
    let mut g: i64 = 0;
    let mut inexact = false;
    for &v in a {
        let (n, i) = int_arg("gcd", e, v)?;
        inexact |= i;
        let (mut x, mut y) = (g.abs(), n.abs());
        while y != 0 {
            let t = y;
            y = x % y;
            x = t;
        }
        g = x;
    }
    Ok(int_result(g, inexact))
}

fn p_lcm(e: &mut Engine, a: &[Value]) -> PResult {
    if a.iter().any(|&v| !matches!(v, Value::Fixnum(_)))
        && a.iter().all(|&v| is_exact_int(e, v))
    {
        let mut l = BigInt::from_i64(1);
        for &v in a {
            let n = as_exact(e, v).expect("exact");
            if n.is_zero() {
                return Ok(Value::Fixnum(0));
            }
            let g = l.gcd(&n);
            let (q, _) = l.divrem(&g).expect("gcd of non-zeros is non-zero");
            l = q.mul(&n).abs();
            if l.bit_len() > MAX_EXACT_BITS {
                return Err(too_big("lcm"));
            }
        }
        return norm(e, "lcm", l);
    }
    let mut l: i64 = 1;
    let mut inexact = false;
    for &v in a {
        let (n, i) = int_arg("lcm", e, v)?;
        inexact |= i;
        if n == 0 {
            // R7RS: `(lcm 32.0 0)` is `0.0`, so the zero shortcut still has
            // to carry the exactness of what it saw.
            return Ok(int_result(0, inexact || a.iter().any(is_inexact)));
        }
        let (mut x, mut y) = (l.abs(), n.abs());
        while y != 0 {
            let t = y;
            y = x % y;
            x = t;
        }
        l = (l / x).saturating_mul(n).abs();
    }
    Ok(int_result(l, inexact))
}

fn is_inexact(v: &Value) -> bool {
    matches!(v, Value::Flonum(_))
}

/// `(exact-integer-sqrt n)` returns two values: the root and the remainder.
/// Newton's method on integers: it converges from above and the invariant
/// `r*r <= n` is checked exactly, so the answer is the true floor of the
/// square root however large `n` is.
fn big_isqrt(n: &BigInt) -> BigInt {
    if n.is_zero() {
        return BigInt::zero();
    }
    let one = BigInt::from_i64(1);
    let two = BigInt::from_i64(2);
    // Start at 2^ceil(bits/2), which is >= sqrt(n), so the iteration
    // descends and cannot overshoot downwards.
    let mut x = one.shl((n.bit_len() / 2 + 1) as u32);
    loop {
        // y = (x + n/x) / 2
        let (q, _) = n.divrem(&x).expect("x is non-zero");
        let (y, _) = x.add(&q).divrem(&two).expect("two is non-zero");
        if y.cmp(&x) != Ordering::Less {
            break;
        }
        x = y;
    }
    x
}

fn p_exact_integer_sqrt(e: &mut Engine, a: &[Value]) -> PResult {
    let v0 = one("exact-integer-sqrt", a)?;
    if is_exact_int(e, v0) && !matches!(v0, Value::Fixnum(_)) {
        let n = as_exact(e, v0).expect("exact");
        if n.is_negative() {
            return Err(err("exact-integer-sqrt: expects a non-negative exact integer"));
        }
        let r = big_isqrt(&n);
        let rem = n.sub(&r.mul(&r));
        let rv = norm(e, "exact-integer-sqrt", r)?;
        let remv = norm(e, "exact-integer-sqrt", rem)?;
        return Ok(e.alloc(Obj::Values(vec![rv, remv])));
    }
    match one("exact-integer-sqrt", a)? {
        Value::Fixnum(n) if n >= 0 => {
            // Checked, because `(r + 1) * (r + 1)` overflows near i64::MAX and
            // wraps negative -- which made the loop below run forever. Found
            // by the R7RS suite, which tests the boundary.
            let mut r = (n as f64).sqrt() as i64;
            while r > 0 && r.checked_mul(r).is_none_or(|sq| sq > n) {
                r -= 1;
            }
            while (r + 1)
                .checked_mul(r + 1)
                .is_some_and(|sq| sq <= n)
            {
                r += 1;
            }
            Ok(e.alloc(Obj::Values(vec![
                Value::Fixnum(r),
                Value::Fixnum(n - r * r),
            ])))
        }
        _ => Err(err("exact-integer-sqrt: expects a non-negative exact integer")),
    }
}

/// `floor/` and `truncate/` each return the quotient and remainder as two
/// values, which is why they needed `values` to exist first.
/// `floor` division over bignums: the quotient rounds toward negative
/// infinity and the remainder takes the **divisor's** sign, which is the
/// same correction `modulo` needs and the same place `rem_euclid` was
/// wrong for fixnums.
fn big_floor_divrem(x: &BigInt, y: &BigInt) -> (BigInt, BigInt) {
    let (q, r) = x.divrem(y).expect("non-zero divisor");
    if !r.is_zero() && r.is_negative() != y.is_negative() {
        (q.sub(&BigInt::from_i64(1)), r.add(y))
    } else {
        (q, r)
    }
}

fn div_pair(who: &'static str, e: &mut Engine, a: &[Value], floor: bool) -> PResult {
    if let Some((x, y)) = big_pair(who, e, a)? {
        let (q, r) = if floor {
            big_floor_divrem(&x, &y)
        } else {
            x.divrem(&y).expect("non-zero divisor")
        };
        let qv = norm(e, who, q)?;
        let rv = norm(e, who, r)?;
        return Ok(e.alloc(Obj::Values(vec![qv, rv])));
    }
    let (x, y, inexact) = int_pair(who, e, a)?;
    // The floor remainder takes the sign of the divisor, which is the same
    // definition `modulo` needed -- and the same place `rem_euclid` was wrong.
    let (q, r) = if floor {
        let r = ((x % y) + y) % y;
        ((x - r) / y, r)
    } else {
        (x / y, x % y)
    };
    Ok(e.alloc(Obj::Values(vec![
        int_result(q, inexact),
        int_result(r, inexact),
    ])))
}

fn p_floor_div(e: &mut Engine, a: &[Value]) -> PResult {
    div_pair("floor/", e, a, true)
}
fn p_truncate_div(e: &mut Engine, a: &[Value]) -> PResult {
    div_pair("truncate/", e, a, false)
}
fn p_floor_quotient(e: &mut Engine, a: &[Value]) -> PResult {
    if let Some((x, y)) = big_pair("floor-quotient", e, a)? {
        let (q, _) = big_floor_divrem(&x, &y);
        return norm(e, "floor-quotient", q);
    }
    let (x, y, inexact) = int_pair("floor-quotient", e, a)?;
    let r = x.checked_rem(y).unwrap_or(0).wrapping_add(y).checked_rem(y).unwrap_or(0);
    Ok(int_result(x.wrapping_sub(r).wrapping_div(y), inexact))
}
fn p_floor_remainder(e: &mut Engine, a: &[Value]) -> PResult {
    if let Some((x, y)) = big_pair("floor-remainder", e, a)? {
        let (_, r) = big_floor_divrem(&x, &y);
        return norm(e, "floor-remainder", r);
    }
    let (x, y, inexact) = int_pair("floor-remainder", e, a)?;
    let r = x.checked_rem(y).unwrap_or(0);
    Ok(int_result(
        r.wrapping_add(y).checked_rem(y).unwrap_or(0),
        inexact,
    ))
}

/// Without `ratios`, every exact number is an integer: its numerator is
/// itself and its denominator is 1.
/// An inexact number's numerator and denominator in lowest terms, as
/// flonums.
///
/// The old code refused these, blaming the absent `ratios` feature -- which
/// was the wrong excuse. **An `f64` is already exactly p / 2^k**, so its
/// rational form needs no rational *type*: double until the value is
/// integral, and the count of doublings is the power of two. `(denominator
/// 5.5)` is 2.0, and R7RS wants the result inexact because the argument was.
///
/// What `ratios` really costs is still visible next door: `(denominator
/// (/ 6 4))` cannot be 2, because §4.5 makes `(/ 6 4)` the flonum 1.5 rather
/// than the exact 3/2. That one is a genuine decline; this was a bug wearing
/// its coat.
fn exact_ratio(who: &str, x: f64) -> Result<(f64, f64), VmError> {
    if !x.is_finite() {
        return Err(err(format!("{who}: {x} is not rational")));
    }
    let mut num = x;
    let mut den = 1.0f64;
    // At most 1075 doublings for any finite f64 (52 mantissa bits plus the
    // subnormal range), so this terminates well before it could run away.
    let mut guard = 0;
    while num.fract() != 0.0 {
        num *= 2.0;
        den *= 2.0;
        guard += 1;
        if guard > 1100 {
            return Err(err(format!("{who}: {x} has no exact ratio")));
        }
    }
    Ok((num, den))
}

fn p_numerator(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("numerator", a)?;
    match v {
        _ if is_exact_int(e, v) => Ok(v),
        Value::Flonum(x) => exact_ratio("numerator", x).map(|(n, _)| Value::Flonum(n)),
        _ => Err(err(format!(
            "numerator: {} is not a rational number",
            write_str(e, v)
        ))),
    }
}

fn p_denominator(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("denominator", a)?;
    match v {
        _ if is_exact_int(e, v) => Ok(Value::Fixnum(1)),
        Value::Flonum(x) => exact_ratio("denominator", x).map(|(_, d)| Value::Flonum(d)),
        _ => Err(err(format!(
            "denominator: {} is not a rational number",
            write_str(e, v)
        ))),
    }
}

// ---- characters -------------------------------------------------------

fn char_le(_e: &mut Engine, a: &[Value]) -> PResult {
    char_cmp("char<=?", a, |x, y| x <= y)
}
fn char_ge(_e: &mut Engine, a: &[Value]) -> PResult {
    char_cmp("char>=?", a, |x, y| x >= y)
}
fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}
fn char_ci_eq(_e: &mut Engine, a: &[Value]) -> PResult {
    char_cmp("char-ci=?", a, |x, y| fold(x) == fold(y))
}
fn char_ci_lt(_e: &mut Engine, a: &[Value]) -> PResult {
    char_cmp("char-ci<?", a, |x, y| fold(x) < fold(y))
}
fn char_ci_gt(_e: &mut Engine, a: &[Value]) -> PResult {
    char_cmp("char-ci>?", a, |x, y| fold(x) > fold(y))
}
fn char_ci_le(_e: &mut Engine, a: &[Value]) -> PResult {
    char_cmp("char-ci<=?", a, |x, y| fold(x) <= fold(y))
}
fn char_ci_ge(_e: &mut Engine, a: &[Value]) -> PResult {
    char_cmp("char-ci>=?", a, |x, y| fold(x) >= fold(y))
}
fn char_upper(_e: &mut Engine, a: &[Value]) -> PResult {
    char_pred("char-upper-case?", a, |c| c.is_uppercase())
}
fn char_lower(_e: &mut Engine, a: &[Value]) -> PResult {
    char_pred("char-lower-case?", a, |c| c.is_lowercase())
}
fn char_foldcase(_e: &mut Engine, a: &[Value]) -> PResult {
    match a {
        [Value::Char(c)] => Ok(Value::Char(fold(*c))),
        _ => Err(err("char-foldcase: expects one character")),
    }
}

/// `digit-value` is the numeric value of a digit character, or `#f`.
fn digit_value(_e: &mut Engine, a: &[Value]) -> PResult {
    match a {
        [Value::Char(c)] => Ok(match c.to_digit(10) {
            Some(d) => Value::Fixnum(d as i64),
            None => Value::Bool(false),
        }),
        _ => Err(err("digit-value: expects one character")),
    }
}

// ---- strings ----------------------------------------------------------

fn string_le(e: &mut Engine, a: &[Value]) -> PResult {
    string_compare("string<=?", e, a, |o| o != std::cmp::Ordering::Greater, false)
}
fn string_ge(e: &mut Engine, a: &[Value]) -> PResult {
    string_compare("string>=?", e, a, |o| o != std::cmp::Ordering::Less, false)
}
fn string_ci_lt(e: &mut Engine, a: &[Value]) -> PResult {
    string_compare("string-ci<?", e, a, |o| o == std::cmp::Ordering::Less, true)
}
fn string_ci_gt(e: &mut Engine, a: &[Value]) -> PResult {
    string_compare("string-ci>?", e, a, |o| o == std::cmp::Ordering::Greater, true)
}
fn string_ci_le(e: &mut Engine, a: &[Value]) -> PResult {
    string_compare("string-ci<=?", e, a, |o| o != std::cmp::Ordering::Greater, true)
}
fn string_ci_ge(e: &mut Engine, a: &[Value]) -> PResult {
    string_compare("string-ci>=?", e, a, |o| o != std::cmp::Ordering::Less, true)
}

fn string_foldcase(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("string-foldcase", a)?;
    let cs: Vec<char> = str_chars("string-foldcase", e, v)?
        .iter()
        .flat_map(|c| c.to_lowercase())
        .collect();
    Ok(e.alloc(Obj::Str(cs)))
}

/// `(string-copy! to at from [start [end]])`.
fn string_copy_into(e: &mut Engine, a: &[Value]) -> PResult {
    let (to, at, from) = match a {
        [to, Value::Fixnum(at), from, ..] => (*to, *at as usize, *from),
        _ => return Err(err("string-copy!: expects (to at from [start [end]])")),
    };
    let src = chars_of("string-copy!", e, from)?;
    let start = match a.get(3) {
        Some(Value::Fixnum(n)) => *n as usize,
        None => 0,
        _ => return Err(err("string-copy!: start must be an exact integer")),
    };
    let end = match a.get(4) {
        Some(Value::Fixnum(n)) => *n as usize,
        None => src.len(),
        _ => return Err(err("string-copy!: end must be an exact integer")),
    };
    let r = str_ref("string-copy!", e, to)?;
    let Obj::Str(dst) = e.obj_mut(r) else {
        unreachable!("checked")
    };
    if end > src.len() || start > end || at + (end - start) > dst.len() {
        return Err(err("string-copy!: range out of bounds"));
    }
    dst[at..at + (end - start)].copy_from_slice(&src[start..end]);
    Ok(Value::Unspecified)
}

/// `(string->vector string [start [end]])`.
fn string_to_vector(e: &mut Engine, a: &[Value]) -> PResult {
    let Some(&v) = a.first() else {
        return Err(err("string->vector: expects a string and an optional range"));
    };
    let cs = str_chars("string->vector", e, v)?;
    let (start, end) = range_of("string->vector", a, 1, cs.len())?;
    let items: Vec<Value> = cs[start..end].iter().copied().map(Value::Char).collect();
    Ok(e.vector(items, true))
}

/// `(vector->string vector [start [end]])`.
fn vector_to_string(e: &mut Engine, a: &[Value]) -> PResult {
    let Some(&v) = a.first() else {
        return Err(err("vector->string: expects a vector and an optional range"));
    };
    let r = vec_ref("vector->string", e, v)?;
    let Obj::Vector { items, .. } = e.obj(r) else {
        unreachable!("checked")
    };
    let items = items.clone();
    let (start, end) = range_of("vector->string", a, 1, items.len())?;
    let mut out = Vec::with_capacity(end - start);
    for item in &items[start..end] {
        match item {
            Value::Char(c) => out.push(*c),
            _ => return Err(err("vector->string: not a vector of characters")),
        }
    }
    Ok(e.alloc(Obj::Str(out)))
}

// ---- vectors and lists ------------------------------------------------

/// `(vector-copy! to at from [start [end]])`.
fn vector_copy_into(e: &mut Engine, a: &[Value]) -> PResult {
    let (to, at, from) = match a {
        [to, Value::Fixnum(at), from, ..] => (*to, *at as usize, *from),
        _ => return Err(err("vector-copy!: expects (to at from [start [end]])")),
    };
    let rf = vec_ref("vector-copy!", e, from)?;
    let Obj::Vector { items: src, .. } = e.obj(rf) else {
        unreachable!("checked")
    };
    let src = src.clone();
    let start = match a.get(3) {
        Some(Value::Fixnum(n)) => *n as usize,
        None => 0,
        _ => return Err(err("vector-copy!: start must be an exact integer")),
    };
    let end = match a.get(4) {
        Some(Value::Fixnum(n)) => *n as usize,
        None => src.len(),
        _ => return Err(err("vector-copy!: end must be an exact integer")),
    };
    let rt = vec_ref("vector-copy!", e, to)?;
    let Obj::Vector { items: dst, .. } = e.obj_mut(rt) else {
        unreachable!("checked")
    };
    if end > src.len() || start > end || at + (end - start) > dst.len() {
        return Err(err("vector-copy!: range out of bounds"));
    }
    dst[at..at + (end - start)].copy_from_slice(&src[start..end]);
    Ok(Value::Unspecified)
}

fn vector_append(e: &mut Engine, a: &[Value]) -> PResult {
    let mut out = Vec::new();
    for &v in a {
        let r = vec_ref("vector-append", e, v)?;
        let Obj::Vector { items, .. } = e.obj(r) else {
            unreachable!("checked")
        };
        out.extend(items.iter().copied());
    }
    Ok(e.vector(out, true))
}

fn set_car(e: &mut Engine, a: &[Value]) -> PResult {
    match a {
        [Value::Obj(r), v] => {
            let (r, v) = (*r, *v);
            match e.obj_mut(r) {
                Obj::Pair(car, _) => {
                    *car = v;
                    Ok(Value::Unspecified)
                }
                _ => Err(err("set-car!: not a pair")),
            }
        }
        _ => Err(err("set-car!: expects a pair and a value")),
    }
}

fn set_cdr(e: &mut Engine, a: &[Value]) -> PResult {
    match a {
        [Value::Obj(r), v] => {
            let (r, v) = (*r, *v);
            match e.obj_mut(r) {
                Obj::Pair(_, cdr) => {
                    *cdr = v;
                    Ok(Value::Unspecified)
                }
                _ => Err(err("set-cdr!: not a pair")),
            }
        }
        _ => Err(err("set-cdr!: expects a pair and a value")),
    }
}

// ---- equality ---------------------------------------------------------

fn boolean_eq(_e: &mut Engine, a: &[Value]) -> PResult {
    if a.len() < 2 {
        return Err(err("boolean=?: needs at least two booleans"));
    }
    let mut prev = None;
    for &v in a {
        let Value::Bool(b) = v else {
            return Err(err("boolean=?: expects booleans"));
        };
        if let Some(p) = prev
            && p != b
        {
            return Ok(Value::Bool(false));
        }
        prev = Some(b);
    }
    Ok(Value::Bool(true))
}

fn symbol_eq(e: &mut Engine, a: &[Value]) -> PResult {
    if a.len() < 2 {
        return Err(err("symbol=?: needs at least two symbols"));
    }
    let mut prev = None;
    for &v in a {
        let Value::Symbol(sid) = v else {
            return Err(err("symbol=?: expects symbols"));
        };
        let r = e.resolve(sid);
        if let Some(p) = prev
            && p != r
        {
            return Ok(Value::Bool(false));
        }
        prev = Some(r);
    }
    Ok(Value::Bool(true))
}

// ---- bytevectors ------------------------------------------------------
//
// The heap object has existed since S1 for the reader's `#u8(…)`; these are
// the procedures over it.

fn bv_ref(who: &str, e: &Engine, v: Value) -> Result<crate::value::ObjRef, VmError> {
    match v {
        Value::Obj(r) if matches!(e.obj(r), Obj::Bytevector(_)) => Ok(r),
        _ => Err(err(format!("{who}: not a bytevector: {}", write_str(e, v)))),
    }
}

fn bytes_of(who: &str, e: &Engine, v: Value) -> Result<Vec<u8>, VmError> {
    let r = bv_ref(who, e, v)?;
    let Obj::Bytevector(b) = e.obj(r) else {
        unreachable!("checked")
    };
    Ok(b.clone())
}

fn bv_new(e: &mut Engine, a: &[Value]) -> PResult {
    let mut out = Vec::with_capacity(a.len());
    for &v in a {
        match v {
            Value::Fixnum(n) if (0..=255).contains(&n) => out.push(n as u8),
            _ => return Err(err("bytevector: elements must be exact 0..255")),
        }
    }
    Ok(e.bytevector(out))
}

fn bv_make(e: &mut Engine, a: &[Value]) -> PResult {
    let (n, fill) = match a {
        [Value::Fixnum(n)] => (*n, 0u8),
        [Value::Fixnum(n), Value::Fixnum(f)] if (0..=255).contains(f) => (*n, *f as u8),
        _ => return Err(err("make-bytevector: expects a length and an optional byte")),
    };
    Ok(e.bytevector(filled("make-bytevector", n, fill)?))
}

fn bv_is(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("bytevector?", a)?;
    Ok(Value::Bool(
        matches!(v, Value::Obj(r) if matches!(e.obj(r), Obj::Bytevector(_))),
    ))
}

fn bv_length(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("bytevector-length", a)?;
    Ok(Value::Fixnum(bytes_of("bytevector-length", e, v)?.len() as i64))
}

fn bv_u8_ref(e: &mut Engine, a: &[Value]) -> PResult {
    match a {
        [v, Value::Fixnum(i)] => {
            let b = bytes_of("bytevector-u8-ref", e, *v)?;
            b.get(*i as usize)
                .map(|x| Value::Fixnum(*x as i64))
                .ok_or_else(|| err(format!("bytevector-u8-ref: index {i} out of range")))
        }
        _ => Err(err("bytevector-u8-ref: expects a bytevector and an index")),
    }
}

fn bv_u8_set(e: &mut Engine, a: &[Value]) -> PResult {
    match a {
        [v, Value::Fixnum(i), Value::Fixnum(x)] if (0..=255).contains(x) => {
            let r = bv_ref("bytevector-u8-set!", e, *v)?;
            let (i, x) = (*i as usize, *x as u8);
            let Obj::Bytevector(b) = e.obj_mut(r) else {
                unreachable!("checked")
            };
            match b.get_mut(i) {
                Some(slot) => {
                    *slot = x;
                    Ok(Value::Unspecified)
                }
                None => Err(err(format!("bytevector-u8-set!: index {i} out of range"))),
            }
        }
        _ => Err(err("bytevector-u8-set!: expects a bytevector, an index and a byte")),
    }
}

fn bv_copy(e: &mut Engine, a: &[Value]) -> PResult {
    let v = match a.first() {
        Some(v) => *v,
        None => return Err(err("bytevector-copy: expects a bytevector")),
    };
    let b = bytes_of("bytevector-copy", e, v)?;
    let start = match a.get(1) {
        Some(Value::Fixnum(n)) => *n as usize,
        None => 0,
        _ => return Err(err("bytevector-copy: start must be an exact integer")),
    };
    let end = match a.get(2) {
        Some(Value::Fixnum(n)) => *n as usize,
        None => b.len(),
        _ => return Err(err("bytevector-copy: end must be an exact integer")),
    };
    if end > b.len() || start > end {
        return Err(err("bytevector-copy: range out of bounds"));
    }
    Ok(e.bytevector(b[start..end].to_vec()))
}

fn bv_append(e: &mut Engine, a: &[Value]) -> PResult {
    let mut out = Vec::new();
    for &v in a {
        out.extend(bytes_of("bytevector-append", e, v)?);
    }
    Ok(e.bytevector(out))
}

fn utf8_to_string(e: &mut Engine, a: &[Value]) -> PResult {
    let v = match a.first() {
        Some(v) => *v,
        None => return Err(err("utf8->string: expects a bytevector")),
    };
    let b = bytes_of("utf8->string", e, v)?;
    let (start, end) = range_of("utf8->string", a, 1, b.len())?;
    match String::from_utf8(b[start..end].to_vec()) {
        Ok(text) => Ok(e.string(&text)),
        Err(_) => Err(err("utf8->string: not valid UTF-8")),
    }
}

fn string_to_utf8(e: &mut Engine, a: &[Value]) -> PResult {
    let v = match a.first() {
        Some(v) => *v,
        None => return Err(err("string->utf8: expects a string")),
    };
    let cs = str_chars("string->utf8", e, v)?;
    // The range is in CHARACTERS, and the result in bytes.
    let (start, end) = range_of("string->utf8", a, 1, cs.len())?;
    let text: String = cs[start..end].iter().collect();
    Ok(e.bytevector(text.into_bytes()))
}

// ── the system interface, and `features` ────────────────────────────────
//
// §2.3 committed to `(features)` being HONEST -- that is the whole obligation
// taken on by not implementing the numeric tower -- and until now it did not
// exist at all, which is worse than answering wrongly.

fn p_features(e: &mut Engine, _a: &[Value]) -> PResult {
    let mut names: Vec<&str> = vec!["r7rs", "ieee-float", "scm"];
    // **Claimed as of S18**: exact integers are unbounded
    // (docs/numeric-tower.md). The feature identifier is a promise, so it
    // is claimed only now that the fuzzer exercises big literals and the
    // tiers agree on them.
    names.push("exact-closed");
    // NOT claimed, and each absence is a decision recorded in the plan:
    //   ratios        -- no exact rationals, and that is a DECISION rather
    //                    than a gap: `(/ 8 3)` matching Janet's float
    //                    division is deliberate (§4.7), and Steel's `8/3`
    //                    silently turned `lorenz` into bignum arithmetic
    //   full-unicode  -- no case folding or Unicode digit values (§2.3)
    //   exact-complex -- no complex numbers at all
    if cfg!(unix) {
        names.push("posix");
        names.push("unix");
    }
    if cfg!(target_os = "macos") {
        names.push("darwin");
    }
    if cfg!(target_os = "linux") {
        names.push("gnu-linux");
    }
    if cfg!(target_arch = "aarch64") {
        names.push("aarch64");
    }
    if cfg!(target_arch = "x86_64") {
        names.push("x86-64");
    }
    if cfg!(target_pointer_width = "64") {
        names.push("lp64");
    }
    let syms: Vec<Value> = names.iter().map(|n| e.sym(n)).collect();
    Ok(e.list(&syms))
}

fn p_get_env(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("get-environment-variable", a)?;
    let name: String = str_chars("get-environment-variable", e, v)?.iter().collect();
    match std::env::var(&name) {
        Ok(val) => Ok(e.string(&val)),
        Err(_) => Ok(Value::Bool(false)),
    }
}

fn p_get_envs(e: &mut Engine, _a: &[Value]) -> PResult {
    let pairs: Vec<Value> = std::env::vars()
        .map(|(k, v)| {
            let k = e.string(&k);
            let v = e.string(&v);
            e.cons(k, v)
        })
        .collect();
    Ok(e.list(&pairs))
}

fn p_command_line(e: &mut Engine, _a: &[Value]) -> PResult {
    let args: Vec<Value> = std::env::args().map(|a| e.string(&a)).collect();
    Ok(e.list(&args))
}

fn now_secs() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn p_current_second(_e: &mut Engine, _a: &[Value]) -> PResult {
    Ok(Value::Flonum(now_secs()))
}

/// Jiffies are microseconds here, which `jiffies-per-second` reports.
fn p_current_jiffy(_e: &mut Engine, _a: &[Value]) -> PResult {
    Ok(Value::Fixnum((now_secs() * 1e6) as i64))
}

fn p_jiffies_per_second(_e: &mut Engine, _a: &[Value]) -> PResult {
    Ok(Value::Fixnum(1_000_000))
}

fn p_exit(_e: &mut Engine, a: &[Value]) -> PResult {
    let code = match a.first() {
        Some(Value::Fixnum(n)) => *n as i32,
        Some(Value::Bool(false)) => 1,
        _ => 0,
    };
    // `process::exit` does not flush Rust's stdout buffer; a script's last
    // line would vanish.
    use std::io::Write;
    let _ = std::io::stdout().flush();
    std::process::exit(code);
}

// ── files ───────────────────────────────────────────────────────────────
//
// Enough of `(scheme file)` to be truthful: a missing file raises a FILE
// error, which `file-error?` can then identify -- the suite tests exactly
// that, and stubbing it would have been a lie dressed as a pass.

fn file_err(e: &mut Engine, msg: &str) -> VmError {
    let m = e.string(msg);
    let obj = e.error_obj(m, Value::Null, ErrorKind::File);
    let text = write_str(e, obj);
    VmError::Raised(obj, text)
}

/// A file's name as the system takes it: a leading `~` or `~/` is HOME, as a
/// shell has it, so (load "~/devel/x.scm") is the file a terminal's `ls
/// ~/devel/x.scm` lists (Kevin, 2026-11-23); the prompt's TAB completes
/// `~/` names too. Anything else, and with no HOME, as it is.
pub(crate) fn home_path(path: &str, home: Option<&str>) -> String {
    match (home, path.strip_prefix('~')) {
        (Some(home), Some("")) => home.to_string(),
        (Some(home), Some(rest)) if rest.starts_with('/') => format!("{home}{rest}"),
        _ => path.to_string(),
    }
}

fn system_path(path: &str) -> String {
    home_path(path, std::env::var("HOME").ok().as_deref())
}

fn p_file_exists(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("file-exists?", a)?;
    let path: String = str_chars("file-exists?", e, v)?.iter().collect();
    Ok(Value::Bool(std::path::Path::new(&system_path(&path)).exists()))
}

fn p_delete_file(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("delete-file", a)?;
    let path: String = str_chars("delete-file", e, v)?.iter().collect();
    match std::fs::remove_file(system_path(&path)) {
        Ok(()) => Ok(Value::Unspecified),
        Err(err_io) => Err(file_err(e, &format!("delete-file: {path}: {err_io}"))),
    }
}

fn p_open_input_file(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("open-input-file", a)?;
    let path: String = str_chars("open-input-file", e, v)?.iter().collect();
    match std::fs::read_to_string(system_path(&path)) {
        Ok(text) => Ok(e.port(PortKind::StringIn {
            chars: text.chars().collect(),
            pos: 0,
        })),
        Err(err_io) => Err(file_err(e, &format!("open-input-file: {path}: {err_io}"))),
    }
}

/// `(open-output-file path)`: truncates the file now, so a failure to
/// create it is reported here as a file error, and writes reach it on flush
/// and close.
fn p_open_output_file(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("open-output-file", a)?;
    let path: String = str_chars("open-output-file", e, v)?.iter().collect();
    let real = system_path(&path);
    match std::fs::File::create(&real) {
        Ok(_) => Ok(e.port(PortKind::FileOut { path: real, buf: String::new() })),
        Err(err_io) => Err(file_err(e, &format!("open-output-file: {path}: {err_io}"))),
    }
}

/// What the built-ins are, for `doc` and `signature` -- a primitive has no
/// definition to carry a docstring: name, how it is called, what it does.
/// Begun (Kevin, 2026-11-23: "(doc 'load)" answered #f) with `load` and
/// the names the REPL's banner says to try; any built-in can be added.
const BUILTIN_DOCS: &[(&str, &str, &str)] = &[
    (
        "load",
        "(load filename)",
        "Read the file FILENAME and evaluate its forms in order, at top level, \
         as if each were typed at the REPL; its value is the last form's. A \
         relative FILENAME is from the current directory, where the program \
         was started; ~/ at its start is your home directory. Loading a changed file again redefines what it defines. \
         An error stops the load at that form, keeping what came before, and \
         the backtrace names the file and line.",
    ),
    (
        "map",
        "(map proc list1 list2 ...)",
        "A list of (proc x1 x2 ...) for the lists' elements taken in step: \
         (map + '(1 2) '(10 20)) is (11 22). It stops at the shortest list.",
    ),
    (
        "doc",
        "(doc 'name)",
        "NAME's docstring, or #f when it has none. A definition has one when \
         its body begins with a string: (define (f x) \"Adds one.\" (+ x 1)).",
    ),
    (
        "signature",
        "(signature 'name)",
        "How NAME is called, as a string -- its parameters, optional and \
         keyword ones included -- or #f when NAME is not a procedure.",
    ),
    (
        "apropos",
        "(apropos \"text\")",
        "The global names containing TEXT, sorted, then those whose \
         docstring contains it, as a list of symbols; case does not matter. \
         With no argument, every global name.",
    ),
];

/// `(load path)`: read and evaluate every form in the file at top level,
/// naming the file in backtraces. Nested evaluation is ordinary here: the
/// explicit stack is what makes it so. The file is its own handler
/// segment (`Vm::in_segment`): an error in it that nothing in the file
/// handles stops the load and is raised HERE, at the `load`, for a handler
/// outside to catch.
fn load_prim(vm: &mut Vm, a: &[Value]) -> PResult {
    let v = one("load", a)?;
    let path: String = str_chars("load", &vm.engine, v)?.iter().collect();
    let text = std::fs::read_to_string(system_path(&path))
        .map_err(|io| file_err(&mut vm.engine, &format!("load: {path}: {io}")))?;
    vm.in_segment(|vm| vm.eval_str_named(&text, &path))
}

/// `(macroexpand form)`: the form with every macro use at its head
/// expanded, to a fixed point. `(macroexpand-1 form)`: one step, or the
/// form itself if its head is not a macro. Both strip the hygiene renames,
/// as `quote` does: the result is for reading, and `if.724` is not.
fn macroexpand(vm: &mut Vm, a: &[Value]) -> PResult {
    let mut form = one("macroexpand", a)?;
    for _ in 0..10_000 {
        match vm.expand_once(form)? {
            Some(next) => form = next,
            None => return Ok(vm.strip_renames(form)),
        }
    }
    Err(err("macroexpand: expansion did not terminate"))
}

fn macroexpand_1(vm: &mut Vm, a: &[Value]) -> PResult {
    let form = one("macroexpand-1", a)?;
    let out = vm.expand_once(form)?.unwrap_or(form);
    Ok(vm.strip_renames(out))
}

/// `(%tier-stats)` -> `(tier compiled-units declined-units interp-forms
/// last-decline)`: what the bytecode tier ran and what it handed to T0.
fn tier_stats(vm: &mut Vm, _a: &[Value]) -> PResult {
    let tier = vm.engine.sym(match vm.tier() {
        crate::code::Tier::T0 => "t0",
        crate::code::Tier::T1 => "t1",
    });
    let units = Value::Fixnum(vm.compiled_units() as i64);
    let fallbacks = Value::Fixnum(vm.tier_fallbacks() as i64);
    let interp = Value::Fixnum(vm.interp_forms() as i64);
    let why = match vm.last_decline().map(str::to_string) {
        Some(w) => vm.engine.string(&w),
        None => Value::Bool(false),
    };
    Ok(vm.engine.list(&[tier, units, fallbacks, interp, why]))
}

/// `(doc 'name)` -> its docstring, or `#f`.
fn doc_prim(vm: &mut Vm, a: &[Value]) -> PResult {
    let Some(sym) = named_arg("doc", a)? else {
        return Ok(Value::Bool(false));
    };
    match vm.doc_of(sym) {
        Some(d) => {
            let d = d.to_string();
            Ok(vm.engine.string(&d))
        }
        None => Ok(Value::Bool(false)),
    }
}

/// `(signature 'name)` -> how to call it, as a string, or `#f`.
fn signature_prim(vm: &mut Vm, a: &[Value]) -> PResult {
    let Some(sym) = named_arg("signature", a)? else {
        return Ok(Value::Bool(false));
    };
    match vm.signature_of(sym) {
        Some(sig) => Ok(vm.engine.string(&sig)),
        None => Ok(Value::Bool(false)),
    }
}

/// `(%syntax-names)` -> every name bound as syntax, as a list of symbols:
/// the compiler's own forms and every macro. `apropos` lists the variables
/// only, so an editor asks both before it calls a name unbound.
fn syntax_names_prim(vm: &mut Vm, a: &[Value]) -> PResult {
    if !a.is_empty() {
        return Err(err("%syntax-names: expects no arguments"));
    }
    let vals: Vec<Value> = vm.syntax_names().iter().map(|n| vm.engine.sym(n)).collect();
    Ok(vm.engine.list(&vals))
}

/// `(apropos "text")` -> the matching global names, as a list of symbols:
/// first every name containing TEXT, sorted, then every other name whose
/// docstring contains it, case-insensitively, sorted. With no argument,
/// every global name.
///
/// The docstring half is what makes a concept findable when the name is
/// not the word a reader knows: `(apropos "vase")` reaches a host's
/// `revolve`. Names stay first because a name hit is the strong one, which
/// is the order ray's Janet `apropos` already had.
fn apropos_prim(vm: &mut Vm, a: &[Value]) -> PResult {
    let prefix = match a {
        [] => String::new(),
        [v] => match v {
            Value::Obj(r) => match vm.engine.obj(*r) {
                Obj::Str(chars) => chars.iter().collect(),
                _ => return Err(err("apropos: expects a string or a symbol")),
            },
            Value::Symbol(s) => vm.engine.interner.sym_name(*s).to_string(),
            _ => return Err(err("apropos: expects a string or a symbol")),
        },
        _ => return Err(err("apropos: expects one argument")),
    };
    let needle = prefix.to_lowercase();
    let (mut names, mut in_doc) = (Vec::new(), Vec::new());
    for (n, doc) in vm.global_names_with_docs() {
        // A renamed template identifier is hygiene's business, not a user's.
        if n.contains('.') && n.parse::<f64>().is_err() {
            continue;
        }
        if n.contains(&prefix) {
            names.push(n.to_string());
        } else if doc.is_some_and(|d| d.to_lowercase().contains(&needle)) {
            in_doc.push(n.to_string());
        }
    }
    names.sort();
    names.dedup();
    in_doc.sort();
    in_doc.dedup();
    names.append(&mut in_doc);
    let vals: Vec<Value> = names.iter().map(|n| vm.engine.sym(n)).collect();
    Ok(vm.engine.list(&vals))
}

/// The one argument shared by `doc` and `signature`: a symbol, or a string
/// naming one.
fn named_arg(who: &str, a: &[Value]) -> Result<Option<SymId>, VmError> {
    match a {
        [Value::Symbol(s)] => Ok(Some(*s)),
        _ => Err(err(format!("{who}: expects a quoted symbol"))),
    }
}

/// Reached only if `Vm::apply` stopped recognising `call/cc`.
fn callcc_placeholder(_e: &mut Engine, _a: &[Value]) -> PResult {
    Err(err("call/cc: not dispatched by the machine"))
}

pub fn install(vm: &mut Vm) {
    vm.define_prim("+", add);
    vm.define_prim("-", sub);
    vm.define_prim("*", mul);
    vm.define_prim("/", div);
    vm.define_prim("=", num_eq);
    vm.define_prim("<", lt);
    vm.define_prim(">", gt);
    vm.define_prim("<=", le);
    vm.define_prim(">=", ge);
    vm.define_prim("cons", cons);
    vm.define_prim("car", car);
    vm.define_prim("cdr", cdr);
    vm.define_prim("null?", is_null);
    vm.define_prim("pair?", is_pair);
    vm.define_prim("not", not);
    vm.define_prim("zero?", is_zero);
    vm.define_prim("eq?", eq);
    vm.define_prim("eqv?", eqv);
    vm.define_prim("equal?", equal);
    vm.define_prim("list", list);
    vm.define_prim("length", length);
    vm.define_prim("vector", vector);
    vm.define_prim("vector-ref", vector_ref);
    vm.define_prim("vector-length", vector_length);
    vm.define_prim("keyword?", is_keyword);
    vm.define_prim("symbol?", is_symbol);
    vm.define_prim("apply", apply_placeholder);
    // Recognised by `Vm::apply`, which is why the body here is unreachable:
    // a PrimFn cannot call a procedure, and call/cc's whole job is to.
    vm.define_prim("call-with-current-continuation", callcc_placeholder);
    vm.define_prim("dynamic-wind", callcc_placeholder);
    vm.define_prim("values", values_prim);
    vm.define_prim("call-with-values", apply_placeholder);
    vm.define_prim("eval", apply_placeholder);
    vm.define_prim("sin", p_sin);
    vm.define_prim("cos", p_cos);
    vm.define_prim("tan", p_tan);
    vm.define_prim("asin", p_asin);
    vm.define_prim("acos", p_acos);
    vm.define_prim("atan", p_atan);
    vm.define_prim("exp", p_exp);
    vm.define_prim("log", p_log);
    vm.define_prim("sqrt", p_sqrt);
    vm.define_prim("expt", p_expt);
    vm.define_prim("floor", p_floor);
    vm.define_prim("ceiling", p_ceiling);
    vm.define_prim("truncate", p_truncate);
    vm.define_prim("round", p_round);
    vm.define_prim("abs", p_abs);
    vm.define_prim("quotient", p_quotient);
    vm.define_prim("remainder", p_remainder);
    vm.define_prim("modulo", p_modulo);
    vm.define_prim("min", p_min);
    vm.define_prim("max", p_max);
    vm.define_prim("exact->inexact", p_exact_to_inexact);
    vm.define_prim("inexact", p_exact_to_inexact);
    vm.define_prim("exact?", p_is_exact);
    vm.define_prim("number?", p_is_number);
    // Introspection as *values*, which is plan §8 obligation 6. ray
    // generates its API manual from live docstrings; the ray-steel work found
    // Steel had none at all, so a REPL there could not answer "what is this".
    vm.define_vm_prim("%tier-stats", tier_stats);
    vm.define_vm_prim("load", load_prim);
    vm.define_vm_prim("macroexpand", macroexpand);
    vm.define_vm_prim("macroexpand-1", macroexpand_1);
    vm.define_vm_prim("doc", doc_prim);
    vm.define_vm_prim("signature", signature_prim);
    vm.define_vm_prim("apropos", apropos_prim);
    for (name, signature, doc) in BUILTIN_DOCS {
        vm.document_builtin(name, signature, doc);
    }
    vm.define_vm_prim("%syntax-names", syntax_names_prim);
    vm.define_vm_prim("display", display);
    vm.define_vm_prim("write", write_prim);
    vm.define_vm_prim("newline", newline);
    vm.define_vm_prim("write-simple", write_simple);
    vm.define_vm_prim("write-shared", write_shared);
    vm.define_vm_prim("write-char", write_char);
    vm.define_vm_prim("write-string", write_string);
    // ports
    vm.define_prim("open-input-string", open_input_string);
    vm.define_prim("open-output-string", open_output_string);
    vm.define_prim("get-output-string", get_output_string);
    vm.define_vm_prim("read", |vm, a| with_in_port(vm, a, 0, read_datum));
    vm.define_vm_prim("read-char", |vm, a| with_in_port(vm, a, 0, read_char_prim));
    vm.define_vm_prim("peek-char", |vm, a| with_in_port(vm, a, 0, peek_char_prim));
    vm.define_vm_prim("read-line", |vm, a| with_in_port(vm, a, 0, read_line));
    vm.define_prim("eof-object", eof_object);
    vm.define_prim("eof-object?", is_eof_object);
    vm.define_prim("port?", is_port);
    vm.define_prim("input-port?", is_input_port);
    vm.define_prim("output-port?", is_output_port);
    vm.define_prim("textual-port?", is_textual_port);
    vm.define_prim("binary-port?", is_binary_port);
    vm.define_vm_prim("u8-ready?", |vm, a| with_in_port(vm, a, 0, is_u8_ready));
    vm.define_prim("open-input-bytevector", open_input_bytevector);
    vm.define_prim("open-output-bytevector", open_output_bytevector);
    vm.define_prim("get-output-bytevector", get_output_bytevector);
    vm.define_vm_prim("read-u8", |vm, a| with_in_port(vm, a, 0, read_u8));
    vm.define_vm_prim("peek-u8", |vm, a| with_in_port(vm, a, 0, peek_u8));
    vm.define_prim("write-u8", write_u8);
    vm.define_vm_prim("read-bytevector", |vm, a| with_in_port(vm, a, 1, read_bytevector));
    vm.define_prim("read-bytevector!", read_bytevector_into);
    vm.define_prim("write-bytevector", write_bytevector);
    vm.define_prim("flush-output-port", flush_output_port);
    vm.define_prim("input-port-open?", is_input_port_open);
    vm.define_prim("output-port-open?", is_output_port_open);
    vm.define_prim("close-port", close_port);
    vm.define_prim("close-input-port", close_port);
    vm.define_prim("close-output-port", close_port);
    vm.define_vm_prim("char-ready?", |vm, a| with_in_port(vm, a, 0, is_char_ready));
    vm.define_prim("%stdout-port", stdout_port);
    vm.define_prim("%stdin-port", stdin_port);
    vm.define_prim("bitwise-and", p_bit_and);
    vm.define_prim("bitwise-ior", p_bit_ior);
    vm.define_prim("bitwise-xor", p_bit_xor);
    vm.define_prim("bitwise-not", p_bit_not);
    vm.define_prim("arithmetic-shift", p_shift);
    vm.define_prim("bit-count", p_bit_count);
    vm.define_prim("integer-length", p_integer_length);
    vm.define_prim("first-set-bit", p_first_set_bit);
    vm.define_prim("equal-hash", p_equal_hash);
    vm.define_prim("eqv-hash", p_eqv_hash);
    vm.define_prim("string-hash", p_string_hash);
    vm.define_prim("string-ci-hash", p_string_ci_hash);
    vm.define_prim("symbol-hash", p_symbol_hash);
    vm.define_prim("number-hash", p_number_hash);
    vm.define_prim("numvector?", p_numvector_is);
    vm.define_prim("numvector-tag", p_numvector_tag);
    vm.define_prim("make-numvector", p_make_numvector);
    vm.define_prim("numvector-length", p_numvector_length);
    vm.define_prim("numvector-ref", p_numvector_ref);
    vm.define_prim("numvector-set!", p_numvector_set);
    vm.define_prim("numvector-copy", p_numvector_copy);
    vm.define_prim("numvector-copy!", p_numvector_copy_into);
    vm.define_prim("numvector->list", p_numvector_to_list);
    vm.define_prim("list->numvector", p_list_to_numvector);
    vm.define_prim("numvector-fill!", p_numvector_fill);
    vm.define_prim("array?", p_array_is);
    vm.define_prim("array-rank", p_array_rank);
    vm.define_prim("array-dimensions", p_array_dimensions);
    vm.define_prim("array-in-bounds?", p_array_in_bounds);
    vm.define_prim("array-ref", p_array_ref);
    vm.define_prim("%array-set!", p_array_set);
    vm.define_prim("%make-array", p_make_array);
    vm.define_prim("%make-array-view", p_make_array_view);
    vm.define_prim("%array-store", p_array_store);
    vm.define_prim("%array-strides", p_array_strides);
    vm.define_prim("%array-offset", p_array_offset);
    vm.define_prim("%record-type", p_record_type);
    vm.define_prim("%records-in", p_records_in);
    vm.define_prim("%set-record-views!", p_set_record_views);
    vm.define_prim("%record-make", p_record_make);
    vm.define_prim("%record-is?", p_record_is);
    vm.define_prim("%record-get", p_record_get);
    vm.define_prim("%record-put!", p_record_put);
    vm.define_prim("%stderr-port", stderr_port);
    // vectors, including the growable addition
    vm.define_prim("make-vector", make_vector);
    vm.define_prim("vector-set!", vector_set);
    vm.define_prim("vector-push!", vector_push);
    vm.define_prim("vector-pop!", vector_pop);
    vm.define_prim("vector->list", vector_to_list);
    vm.define_prim("list->vector", list_to_vector);
    vm.define_prim("vector-fill!", vector_fill);
    vm.define_prim("string-fill!", string_fill);
    vm.define_prim("vector-copy", vector_copy);
    vm.define_prim("vector?", is_vector);
    // strings
    vm.define_prim("string-length", string_length);
    vm.define_prim("%string-search", string_search);
    vm.define_prim("string-ref", string_ref);
    vm.define_prim("string-set!", string_set);
    vm.define_prim("make-string", make_string);
    vm.define_prim("string", string_from_chars);
    vm.define_prim("string-append", string_append);
    vm.define_prim("substring", substring);
    vm.define_prim("string->list", string_to_list);
    vm.define_prim("list->string", list_to_string);
    vm.define_prim("string=?", string_eq);
    vm.define_prim("string<?", string_lt);
    vm.define_prim("string>?", string_gt);
    vm.define_prim("string-ci=?", string_ci_eq);
    vm.define_prim("string-upcase", string_upcase);
    vm.define_prim("string-downcase", string_downcase);
    vm.define_prim("string-copy", string_copy);
    vm.define_prim("string?", is_string);
    // the name-ish conversions
    vm.define_prim("string->symbol", string_to_symbol);
    vm.define_prim("symbol->string", symbol_to_string);
    vm.define_prim("string->keyword", string_to_keyword);
    vm.define_prim("keyword->string", keyword_to_string);
    vm.define_prim("string->number", string_to_number);
    vm.define_prim("number->string", number_to_string);
    // characters
    vm.define_prim("char->integer", char_to_integer);
    vm.define_prim("integer->char", integer_to_char);
    vm.define_prim("char?", is_char);
    vm.define_prim("char=?", char_eq);
    vm.define_prim("char<?", char_lt);
    vm.define_prim("char>?", char_gt);
    vm.define_prim("char-upcase", char_upcase);
    vm.define_prim("char-downcase", char_downcase);
    vm.define_prim("char-alphabetic?", char_alpha);
    vm.define_prim("char-numeric?", char_numeric);
    vm.define_prim("char-whitespace?", char_white);
    // format, and errors
    vm.define_prim("format", format);
    vm.define_prim("error", error_prim);
    vm.define_prim("%raise", raise_prim);
    vm.define_prim("error-object?", is_error_object);
    vm.define_prim("error-object-message", error_object_message);
    vm.define_prim("error-object-irritants", error_object_irritants);
    vm.define_prim("read-error?", is_read_error);
    vm.define_prim("file-error?", is_file_error);
    // the remaining predicates
    vm.define_prim("boolean?", is_boolean);
    vm.define_prim("procedure?", is_procedure);
    vm.define_prim("exact-integer?", is_exact_integer);
    vm.define_prim("positive?", is_positive);
    vm.define_prim("negative?", is_negative);
    vm.define_prim("even?", is_even);
    vm.define_prim("odd?", is_odd);
    vm.define_prim("nan?", is_nan);
    // parameters
    vm.define_vm_prim("%make-parameter", make_parameter);
    vm.define_prim("%param-converter", param_converter);
    vm.define_prim("parameter?", is_parameter);
    // randomness, SRFI-27 flavoured
    vm.define_prim("make-random-source", make_random_source);
    vm.define_prim("random-source?", is_random_source);
    vm.define_vm_prim("random-real", random_real);
    vm.define_vm_prim("random-integer", random_integer);
    vm.define_vm_prim("random-source-state-ref", random_source_state_ref);
    vm.define_vm_prim("random-source-state-set!", random_source_state_set);
    vm.define_vm_prim("random-source-randomize!", random_source_randomize);
    vm.define_vm_prim(
        "random-source-pseudo-randomize!",
        random_source_pseudo_randomize,
    );
    // quasiquote's runtime, under names nothing will shadow
    vm.define_prim("%qq-cons", qq_cons);
    vm.define_prim("%qq-append", qq_append);
    vm.define_prim("%qq-list->vector", qq_list_to_vector);
    // the cheap tail: numbers
    vm.define_prim("real?", p_is_real);
    // Every number here is real, so the top of the tower is the whole tower.
    vm.define_prim("complex?", p_is_number);
    vm.define_prim("rational?", p_is_rational);
    vm.define_prim("integer?", p_is_integer);
    vm.define_prim("inexact?", p_is_inexact);
    vm.define_prim("finite?", p_is_finite);
    vm.define_prim("infinite?", p_is_infinite);
    vm.define_prim("exact", p_exact);
    vm.define_prim("inexact->exact", p_exact);
    vm.define_prim("square", p_square);
    vm.define_prim("gcd", p_gcd);
    vm.define_prim("lcm", p_lcm);
    vm.define_prim("exact-integer-sqrt", p_exact_integer_sqrt);
    vm.define_prim("floor/", p_floor_div);
    vm.define_prim("truncate/", p_truncate_div);
    vm.define_prim("floor-quotient", p_floor_quotient);
    vm.define_prim("floor-remainder", p_floor_remainder);
    vm.define_prim("truncate-quotient", p_quotient);
    vm.define_prim("truncate-remainder", p_remainder);
    vm.define_prim("numerator", p_numerator);
    vm.define_prim("denominator", p_denominator);
    // characters
    vm.define_prim("char<=?", char_le);
    vm.define_prim("char>=?", char_ge);
    vm.define_prim("char-ci=?", char_ci_eq);
    vm.define_prim("char-ci<?", char_ci_lt);
    vm.define_prim("char-ci>?", char_ci_gt);
    vm.define_prim("char-ci<=?", char_ci_le);
    vm.define_prim("char-ci>=?", char_ci_ge);
    vm.define_prim("char-upper-case?", char_upper);
    vm.define_prim("char-lower-case?", char_lower);
    vm.define_prim("char-foldcase", char_foldcase);
    vm.define_prim("digit-value", digit_value);
    // strings
    vm.define_prim("string<=?", string_le);
    vm.define_prim("string>=?", string_ge);
    vm.define_prim("string-ci<?", string_ci_lt);
    vm.define_prim("string-ci>?", string_ci_gt);
    vm.define_prim("string-ci<=?", string_ci_le);
    vm.define_prim("string-ci>=?", string_ci_ge);
    vm.define_prim("string-foldcase", string_foldcase);
    vm.define_prim("string-copy!", string_copy_into);
    vm.define_prim("string->vector", string_to_vector);
    vm.define_prim("vector->string", vector_to_string);
    // vectors and lists
    vm.define_prim("vector-copy!", vector_copy_into);
    vm.define_prim("vector-append", vector_append);
    vm.define_prim("set-car!", set_car);
    vm.define_prim("set-cdr!", set_cdr);
    // equality
    vm.define_prim("boolean=?", boolean_eq);
    vm.define_prim("symbol=?", symbol_eq);
    // bytevectors
    vm.define_prim("bytevector", bv_new);
    vm.define_prim("make-bytevector", bv_make);
    vm.define_prim("bytevector?", bv_is);
    vm.define_prim("bytevector-length", bv_length);
    vm.define_prim("bytevector-u8-ref", bv_u8_ref);
    vm.define_prim("bytevector-u8-set!", bv_u8_set);
    vm.define_prim("bytevector-copy", bv_copy);
    vm.define_prim("bytevector-append", bv_append);
    vm.define_prim("utf8->string", utf8_to_string);
    vm.define_prim("string->utf8", string_to_utf8);
    // the system interface
    vm.define_prim("features", p_features);
    vm.define_prim("get-environment-variable", p_get_env);
    vm.define_prim("get-environment-variables", p_get_envs);
    vm.define_prim("command-line", p_command_line);
    vm.define_prim("current-second", p_current_second);
    vm.define_prim("current-jiffy", p_current_jiffy);
    vm.define_prim("jiffies-per-second", p_jiffies_per_second);
    vm.define_prim("exit", p_exit);
    vm.define_prim("emergency-exit", p_exit);
    // files
    vm.define_prim("file-exists?", p_file_exists);
    vm.define_prim("delete-file", p_delete_file);
    vm.define_prim("open-input-file", p_open_input_file);
    vm.define_prim("open-output-file", p_open_output_file);
    // (scm linalg)'s hot procedures, native: prim/linalg.rs
    linalg::install(vm);
    // host objects (lux's plan, M3)
    vm.define_prim("host-object?", p_is_host_object);
    vm.define_prim("host-object-kind", p_host_object_kind);
}

/// `(host-object? x)`: is X a value the host made -- a GPU buffer, a
/// texture -- which Scheme can hold and pass but not look inside?
fn p_is_host_object(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("host-object?", a)?;
    Ok(Value::Bool(matches!(v, Value::Obj(r) if matches!(e.obj(r), Obj::Host(_)))))
}

/// `(host-object-kind x)`: the kind the host named it with, as a symbol --
/// `buffer` for what prints as `#<buffer>`.
fn p_host_object_kind(e: &mut Engine, a: &[Value]) -> PResult {
    let v = one("host-object-kind", a)?;
    if let Value::Obj(r) = v
        && let Obj::Host(h) = e.obj(r)
    {
        let kind = h.kind().to_string();
        return Ok(Value::Symbol(e.interner.symbol(&kind)));
    }
    Err(err(format!("host-object-kind: not a host object: {}", write_str(e, v))))
}

#[cfg(test)]
mod home_paths {
    use super::home_path;

    #[test]
    fn a_leading_tilde_is_home_and_nothing_else_is() {
        let home = Some("/Users/k");
        assert_eq!(home_path("~/devel/x.scm", home), "/Users/k/devel/x.scm");
        assert_eq!(home_path("~", home), "/Users/k");
        assert_eq!(home_path("~bob/x", home), "~bob/x", "another user's home is not looked up");
        assert_eq!(home_path("a/~/b", home), "a/~/b");
        assert_eq!(home_path("x.scm", home), "x.scm");
        assert_eq!(home_path("~/x", None), "~/x", "with no HOME, as it is");
    }
}
