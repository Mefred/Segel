use segel_core::{Program, Type, Value};
use segel_frontend::construction::{Failure, Workspace};
use segel_model::{Limits, evaluate};
use serde::Deserialize;
use serde_json::{Value as Json, json};

const MAX_CASES: usize = 64;
const FUEL: u64 = 10_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Case {
    arguments: Vec<Value>,
    expected: Option<Value>,
}

pub(super) fn check(
    workspace: &Workspace,
    function: &str,
    mut cases: Vec<Case>,
    boundaries: bool,
) -> Result<Json, Failure> {
    let error = |code| Failure {
        code,
        function: Some(function.to_owned()),
        diagnostic: None,
    };
    if cases.len() > MAX_CASES || (cases.is_empty() && !boundaries) {
        return Err(error("invalid_probe_size"));
    }
    let interface = &workspace.inspect(function)?.interface;
    let parameters: Vec<_> = interface
        .parameters
        .iter()
        .map(|binding| binding.ty)
        .collect();
    if boundaries && parameters.iter().any(|ty| matches!(ty, Type::Struct(_))) {
        return Err(error("struct_boundary_requires_explicit_cases"));
    }
    let module = workspace.validation_module()?;
    for case in &cases {
        if case.arguments.len() != parameters.len()
            || case
                .arguments
                .iter()
                .zip(&parameters)
                .any(|(value, ty)| !valid(module.program(), value, *ty))
            || case
                .expected
                .as_ref()
                .is_some_and(|value| !valid(module.program(), value, interface.result))
        {
            return Err(error("invalid_probe_value"));
        }
    }
    let func = module
        .symbols()
        .iter()
        .position(|entry| entry.name == function)
        .ok_or_else(|| error("unknown_function"))?;
    let provided = cases.len();
    if boundaries {
        cases.extend(boundary_cases(&parameters, MAX_CASES - provided));
    }
    let mut assertion_count = 0;
    for (index, case) in cases.iter().enumerate() {
        let outcome = evaluate(
            module.program(),
            func,
            &case.arguments,
            Limits {
                fuel: FUEL,
                ..Limits::default()
            },
        );
        let (kind, observed) = match outcome {
            Ok(value)
                if case
                    .expected
                    .as_ref()
                    .is_none_or(|expected| expected == &value) =>
            {
                assertion_count += usize::from(case.expected.is_some());
                continue;
            }
            Ok(value) => ("mismatch", json!({"kind":"value", "value":value})),
            Err(segel_model::Failure::Trap { kind, span }) => {
                ("trap", json!({"kind":"trap", "trap":kind, "span":span}))
            }
            Err(failure) => (
                "inconclusive",
                json!({"kind":"evaluation_failure", "message":failure.to_string()}),
            ),
        };
        return Ok(json!({
            "outcome": kind, "checked": index + 1, "assertions_passed": assertion_count,
            "witness": {"arguments":case.arguments, "expected":case.expected,
                        "observed":observed, "generated":index >= provided}
        }));
    }
    Ok(json!({
        "outcome":"completed", "checked":cases.len(), "assertions_passed":assertion_count,
        "generated": cases.len() - provided
    }))
}

fn valid(program: &Program, value: &Value, ty: Type) -> bool {
    value.ty() == ty
        && match value {
            Value::Int(_, bits) => ty.width().is_some_and(|w| w == 64 || *bits < (1_u64 << w)),
            Value::Enum { .. } | Value::Boxed(..) => false,
            Value::Struct { ty, fields } => {
                program.structs.get(*ty as usize).is_some_and(|structure| {
                    structure.fields.len() == fields.len()
                        && structure
                            .fields
                            .iter()
                            .zip(fields)
                            .all(|(field, value)| valid(program, value, field.ty))
                })
            }
            Value::F32(_) | Value::F64(_) | Value::Bool(_) | Value::Unit => true,
        }
}

fn boundary_cases(types: &[Type], limit: usize) -> impl Iterator<Item = Case> {
    let options: Vec<_> = types.iter().copied().map(boundary_values).collect();
    let zero: Vec<_> = options.iter().map(|values| values[0].clone()).collect();
    std::iter::once(zero.clone())
        .chain((1..5).flat_map(move |boundary| {
            let zero = &zero;
            options
                .iter()
                .enumerate()
                .filter_map(move |(index, values)| {
                    let value = values.get(boundary)?;
                    let mut arguments = zero.clone();
                    arguments[index] = value.clone();
                    Some(arguments)
                })
                .collect::<Vec<_>>()
        }))
        .take(limit)
        .map(|arguments| Case {
            arguments,
            expected: None,
        })
}

fn boundary_values(ty: Type) -> Vec<Value> {
    if let Some(width) = ty.width() {
        let max_bits = u64::MAX >> (64 - width);
        let choices = if ty.signed() {
            let min_bits = 1_u64 << (width - 1);
            vec![0, min_bits - 1, min_bits, 1, max_bits]
        } else {
            vec![0, max_bits, 1]
        };
        choices
            .into_iter()
            .map(|bits| Value::Int(ty, bits))
            .collect()
    } else {
        match ty {
            Type::F32 => [0.0, -0.0, f32::INFINITY, f32::NEG_INFINITY, f32::NAN]
                .map(|x| Value::F32(x.to_bits()))
                .to_vec(),
            Type::F64 => [0.0, -0.0, f64::INFINITY, f64::NEG_INFINITY, f64::NAN]
                .map(|x| Value::F64(x.to_bits()))
                .to_vec(),
            Type::Unit => vec![Value::Unit],
            Type::Bool => vec![Value::Bool(false), Value::Bool(true)],
            _ => unreachable!("construction interfaces contain primitive types"),
        }
    }
}
