//! Internal SQLite value codec and SQL operation executor for `toasty-core 0.12.0`.

use rusqlite::types::{Value as SqlValue, ValueRef};
use toasty_core::driver::{ExecResponse, operation::{Operation, RawSqlRet, TypedValue}};
use toasty_core::{Schema, schema::db, stmt};

const SQLITE_MAX_BIND_PARAMS: usize = 32_766;
const MAX_EXACT_F32_INT: i64 = 1_i64 << 24;
const MAX_EXACT_F64_INT: i64 = 1_i64 << 53;

enum SqlReturnMode<'a> { Count, Infer, Types(&'a [stmt::Type]) }

fn decode_inferred_value(val: ValueRef<'_>) -> toasty_core::Result<stmt::Value> {
    match val {
        ValueRef::Null => Ok(stmt::Value::Null),
        ValueRef::Integer(n) => Ok(stmt::Value::I64(n)),
        ValueRef::Real(f) if f.is_finite() => Ok(stmt::Value::F64(f)),
        ValueRef::Real(f) => Err(toasty_core::Error::type_conversion(stmt::Value::F64(f), "finite f64")),
        ValueRef::Text(b) => std::str::from_utf8(b)
            .map(|s| stmt::Value::String(s.to_owned()))
            .map_err(|_| toasty_core::Error::type_conversion(stmt::Value::Bytes(b.to_vec()), "String")),
        ValueRef::Blob(b) => Ok(stmt::Value::Bytes(b.to_vec())),
    }
}

fn type_err(val: ValueRef<'_>, to_type: &'static str) -> toasty_core::Error {
    let raw = match decode_inferred_value(val) {
        Ok(v) => v,
        Err(_) => match val {
            ValueRef::Real(f) => stmt::Value::F64(f),
            ValueRef::Text(b) | ValueRef::Blob(b) => stmt::Value::Bytes(b.to_vec()),
            _ => stmt::Value::Null,
        },
    };
    toasty_core::Error::type_conversion(raw, to_type)
}

fn map_rusqlite_error(err: rusqlite::Error) -> toasty_core::Error {
    const SQLITE_READONLY_PRIMARY: i32 = 8;
    let is_readonly = err.sqlite_error_code() == Some(rusqlite::ErrorCode::ReadOnly)
        || err.sqlite_error().is_some_and(|e| (e.extended_code & 0xff) == SQLITE_READONLY_PRIMARY);
    if is_readonly {
        toasty_core::Error::read_only_transaction(err.to_string())
    } else {
        toasty_core::Error::driver_operation_failed(err)
    }
}

fn typed_values_to_rusqlite(params: &[TypedValue]) -> toasty_core::Result<Vec<SqlValue>> {
    if params.len() > SQLITE_MAX_BIND_PARAMS {
        return Err(toasty_core::Error::driver_operation_failed(
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!(
                    "bind parameter count {} exceeds SQLite limit {SQLITE_MAX_BIND_PARAMS}",
                    params.len()
                ),
            ),
        ));
    }
    params.iter().map(|tv| match &tv.value {
        stmt::Value::Null => Ok(SqlValue::Null),
        stmt::Value::Bool(b) => Ok(SqlValue::Integer(i64::from(*b))),
        stmt::Value::I8(v) => Ok(SqlValue::Integer(i64::from(*v))),
        stmt::Value::I16(v) => Ok(SqlValue::Integer(i64::from(*v))),
        stmt::Value::I32(v) => Ok(SqlValue::Integer(i64::from(*v))),
        stmt::Value::I64(v) => Ok(SqlValue::Integer(*v)),
        stmt::Value::U8(v) => Ok(SqlValue::Integer(i64::from(*v))),
        stmt::Value::U16(v) => Ok(SqlValue::Integer(i64::from(*v))),
        stmt::Value::U32(v) => Ok(SqlValue::Integer(i64::from(*v))),
        stmt::Value::U64(v) => i64::try_from(*v)
            .map(SqlValue::Integer)
            .map_err(|_| toasty_core::Error::type_conversion(tv.value.clone(), "i64")),
        stmt::Value::F32(v) => {
            if !v.is_finite() {
                return Err(toasty_core::Error::type_conversion(tv.value.clone(), "finite sqlite REAL"));
            }
            Ok(SqlValue::Real(f64::from(*v)))
        }
        stmt::Value::F64(v) => {
            if !v.is_finite() {
                return Err(toasty_core::Error::type_conversion(tv.value.clone(), "finite sqlite REAL"));
            }
            Ok(SqlValue::Real(*v))
        }
        stmt::Value::String(s) => Ok(SqlValue::Text(s.clone())),
        stmt::Value::Bytes(b) => Ok(SqlValue::Blob(b.clone())),
        stmt::Value::Uuid(u) => Ok(match tv.ty {
            db::Type::Text | db::Type::VarChar(_) => SqlValue::Text(u.to_string()),
            _ => SqlValue::Blob(u.as_bytes().to_vec()),
        }),
        _ => Err(toasty_core::Error::type_conversion(tv.value.clone(), "sqlite")),
    }).collect()
}

fn decode_int<T: TryFrom<i64>>(val: ValueRef<'_>, wrap: fn(T) -> stmt::Value, label: &'static str) -> toasty_core::Result<stmt::Value> {
    match val {
        ValueRef::Integer(n) => T::try_from(n).map(wrap).map_err(|_| type_err(val, label)),
        _ => Err(type_err(val, label)),
    }
}

fn decode_typed_value(val: ValueRef<'_>, ty: &stmt::Type) -> toasty_core::Result<stmt::Value> {
    if matches!(val, ValueRef::Null) {
        return Ok(stmt::Value::Null);
    }
    match (ty, val) {
        (stmt::Type::Null, _) => Err(type_err(val, "Null")),
        (stmt::Type::Bool, ValueRef::Integer(n)) => Ok(stmt::Value::Bool(n != 0)),
        (stmt::Type::I8, _) => decode_int(val, stmt::Value::I8, "i8"),
        (stmt::Type::I16, _) => decode_int(val, stmt::Value::I16, "i16"),
        (stmt::Type::I32, _) => decode_int(val, stmt::Value::I32, "i32"),
        (stmt::Type::I64, _) => decode_int(val, stmt::Value::I64, "i64"),
        (stmt::Type::U8, _) => decode_int(val, stmt::Value::U8, "u8"),
        (stmt::Type::U16, _) => decode_int(val, stmt::Value::U16, "u16"),
        (stmt::Type::U32, _) => decode_int(val, stmt::Value::U32, "u32"),
        (stmt::Type::U64, _) => decode_int(val, stmt::Value::U64, "u64"),
        (stmt::Type::F32, ValueRef::Real(f)) => {
            if !f.is_finite() {
                return Err(type_err(val, "f32"));
            }
            let narrowed = f as f32;
            if !narrowed.is_finite() { Err(type_err(val, "f32")) } else { Ok(stmt::Value::F32(narrowed)) }
        }
        (stmt::Type::F32, ValueRef::Integer(n)) => {
            if !(-MAX_EXACT_F32_INT..=MAX_EXACT_F32_INT).contains(&n) {
                return Err(type_err(val, "f32"));
            }
            Ok(stmt::Value::F32(n as f32))
        }
        (stmt::Type::F64, ValueRef::Real(f)) => {
            if !f.is_finite() { Err(type_err(val, "f64")) } else { Ok(stmt::Value::F64(f)) }
        }
        (stmt::Type::F64, ValueRef::Integer(n)) => {
            if !(-MAX_EXACT_F64_INT..=MAX_EXACT_F64_INT).contains(&n) {
                return Err(type_err(val, "f64"));
            }
            Ok(stmt::Value::F64(n as f64))
        }
        (stmt::Type::String, ValueRef::Text(b)) => std::str::from_utf8(b)
            .map(|s| stmt::Value::String(s.to_owned()))
            .map_err(|_| type_err(val, "String")),
        (stmt::Type::Bytes, ValueRef::Blob(b)) => Ok(stmt::Value::Bytes(b.to_vec())),
        (stmt::Type::Uuid, ValueRef::Blob(b)) => {
            uuid::Uuid::from_slice(b).map(stmt::Value::Uuid).map_err(|_| type_err(val, "Uuid"))
        }
        (stmt::Type::Uuid, ValueRef::Text(b)) => std::str::from_utf8(b)
            .map_err(|_| type_err(val, "Uuid"))
            .and_then(|s| uuid::Uuid::parse_str(s).map(stmt::Value::Uuid).map_err(|_| type_err(val, "Uuid"))),
        (stmt::Type::Union(types), _) => {
            for candidate in types.iter() {
                if let Ok(decoded) = decode_typed_value(val, candidate) {
                    return Ok(decoded);
                }
            }
            Err(type_err(val, "Union"))
        }
        (stmt::Type::Bool, _) => Err(type_err(val, "Bool")),
        (stmt::Type::F32, _) => Err(type_err(val, "f32")),
        (stmt::Type::F64, _) => Err(type_err(val, "f64")),
        (stmt::Type::String, _) => Err(type_err(val, "String")),
        (stmt::Type::Bytes, _) => Err(type_err(val, "Bytes")),
        (stmt::Type::Uuid, _) => Err(type_err(val, "Uuid")),
        _ => Err(type_err(val, "sqlite")),
    }
}

fn decode_rusqlite_row(row: &rusqlite::Row<'_>, ret_tys: Option<&[stmt::Type]>, col_count: usize) -> toasty_core::Result<stmt::Value> {
    let mut fields = Vec::with_capacity(col_count);
    match ret_tys {
        Some(tys) => {
            if tys.len() != col_count {
                return Err(toasty_core::Error::invalid_result(format!(
                    "SQLite result column count mismatch: expected {}, got {col_count}", tys.len()
                )));
            }
            for (idx, ty) in tys.iter().enumerate() {
                fields.push(decode_typed_value(row.get_ref(idx).map_err(map_rusqlite_error)?, ty)?);
            }
        }
        None => {
            for idx in 0..col_count {
                fields.push(decode_inferred_value(row.get_ref(idx).map_err(map_rusqlite_error)?)?);
            }
        }
    }
    Ok(stmt::Value::record_from_vec(fields))
}

fn execute_sql_statement(conn: &rusqlite::Connection, sql: &str, bound: Vec<SqlValue>, mode: SqlReturnMode<'_>) -> toasty_core::Result<ExecResponse> {
    let mut stmt = conn.prepare(sql).map_err(map_rusqlite_error)?;
    let ret_tys = match mode {
        SqlReturnMode::Count => {
            let affected = stmt.execute(rusqlite::params_from_iter(bound)).map_err(map_rusqlite_error)?;
            let count = u64::try_from(affected)
                .map_err(|_| toasty_core::Error::invalid_result("affected row count overflowed u64"))?;
            return Ok(ExecResponse::count(count));
        }
        SqlReturnMode::Infer => None,
        SqlReturnMode::Types(tys) => Some(tys),
    };
    let col_count = stmt.column_count();
    if let Some(tys) = ret_tys && tys.len() != col_count {
        return Err(toasty_core::Error::invalid_result(format!(
            "SQLite result column count mismatch: expected {}, got {col_count}", tys.len()
        )));
    }
    let mut cursor = stmt.query(rusqlite::params_from_iter(bound)).map_err(map_rusqlite_error)?;
    let mut rows = Vec::new();
    while let Some(row) = cursor.next().map_err(map_rusqlite_error)? {
        rows.push(decode_rusqlite_row(row, ret_tys, col_count)?);
    }
    Ok(ExecResponse::value_stream(stmt::ValueStream::from_vec(rows)))
}

fn exec_serialized(conn: &rusqlite::Connection, schema: &Schema, stmt: stmt::Statement, params: &[TypedValue], ret: Option<&[stmt::Type]>) -> toasty_core::Result<ExecResponse> {
    let serializer = toasty_sql::Serializer::sqlite(&schema.db);
    let sql_stmt = toasty_sql::Statement::from(stmt);
    let sql = serializer.serialize(&sql_stmt);
    let bound = typed_values_to_rusqlite(params)?;
    let mode = ret.map_or(SqlReturnMode::Count, SqlReturnMode::Types);
    execute_sql_statement(conn, &sql, bound, mode)
}

pub(crate) fn exec_data_operation(conn: &rusqlite::Connection, schema: &Schema, op: Operation) -> toasty_core::Result<ExecResponse> {
    match op {
        Operation::Insert(ins) => exec_serialized(conn, schema, ins.stmt, &ins.params, ins.ret.as_deref()),
        Operation::QuerySql(q) => exec_serialized(conn, schema, q.stmt, &q.params, q.ret.as_deref()),
        Operation::RawSql(raw) => {
            let bound = typed_values_to_rusqlite(&raw.params)?;
            let mode = match &raw.ret {
                RawSqlRet::None => SqlReturnMode::Count,
                RawSqlRet::Infer => SqlReturnMode::Infer,
                RawSqlRet::Types(tys) => SqlReturnMode::Types(tys.as_slice()),
            };
            execute_sql_statement(conn, &raw.sql, bound, mode)
        }
        Operation::Transaction(_) => Err(toasty_core::Error::unsupported_feature("transaction handled by worker")),
        other => Err(toasty_core::Error::unsupported_feature(format!("SQLite driver does not support operation `{}`", other.name()))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_values_encode_and_reject_overflow_or_unsupported() {
        let uid = uuid::Uuid::from_bytes([7; 16]);
        let params = [
            TypedValue { value: stmt::Value::Null, ty: db::Type::Text },
            TypedValue { value: stmt::Value::Bool(true), ty: db::Type::Boolean },
            TypedValue { value: stmt::Value::U64(42), ty: db::Type::UnsignedInteger(8) },
            TypedValue { value: stmt::Value::Uuid(uid), ty: db::Type::Text },
            TypedValue { value: stmt::Value::Uuid(uid), ty: db::Type::Blob },
        ];
        assert!(matches!(
            typed_values_to_rusqlite(&params).as_deref(),
            Ok([SqlValue::Null, SqlValue::Integer(1), SqlValue::Integer(42), SqlValue::Text(t), SqlValue::Blob(b)])
                if *t == uid.to_string() && *b == uid.as_bytes()
        ));
        assert!(typed_values_to_rusqlite(&[TypedValue { value: stmt::Value::U64(u64::MAX), ty: db::Type::UnsignedInteger(8) }]).is_err());
        assert!(typed_values_to_rusqlite(&[TypedValue { value: stmt::Value::List(Vec::new()), ty: db::Type::Blob }]).is_err());
        assert!(typed_values_to_rusqlite(&[TypedValue { value: stmt::Value::F32(f32::NAN), ty: db::Type::Float(4) }]).is_err());
        assert!(typed_values_to_rusqlite(&[TypedValue { value: stmt::Value::F32(f32::INFINITY), ty: db::Type::Float(4) }]).is_err());
        assert!(typed_values_to_rusqlite(&[TypedValue { value: stmt::Value::F64(f64::NAN), ty: db::Type::Float(8) }]).is_err());
        assert!(typed_values_to_rusqlite(&[TypedValue { value: stmt::Value::F64(f64::NEG_INFINITY), ty: db::Type::Float(8) }]).is_err());
        let too_many = vec![TypedValue { value: stmt::Value::Null, ty: db::Type::Boolean }; SQLITE_MAX_BIND_PARAMS + 1];
        assert!(typed_values_to_rusqlite(&too_many).is_err());
    }

    #[test]
    fn decode_typed_and_inferred_values_enforce_bounds_null_and_types() {
        let uid = uuid::Uuid::from_bytes([3; 16]);
        assert!(matches!(decode_typed_value(ValueRef::Null, &stmt::Type::String), Ok(stmt::Value::Null)));
        assert!(decode_typed_value(ValueRef::Integer(1), &stmt::Type::Null).is_err());
        assert!(matches!(decode_typed_value(ValueRef::Integer(2), &stmt::Type::Bool), Ok(stmt::Value::Bool(true))));
        assert!(decode_typed_value(ValueRef::Integer(128), &stmt::Type::I8).is_err());
        assert!(decode_typed_value(ValueRef::Integer(-1), &stmt::Type::U64).is_err());
        assert!(decode_typed_value(ValueRef::Real(f64::MAX), &stmt::Type::F32).is_err());
        assert!(decode_typed_value(ValueRef::Real(f64::INFINITY), &stmt::Type::F32).is_err());
        assert!(decode_typed_value(ValueRef::Real(f64::NAN), &stmt::Type::F64).is_err());
        assert!(decode_typed_value(ValueRef::Real(f64::NEG_INFINITY), &stmt::Type::F64).is_err());
        assert!(decode_inferred_value(ValueRef::Real(f64::INFINITY)).is_err());
        assert!(decode_typed_value(ValueRef::Integer(MAX_EXACT_F32_INT), &stmt::Type::F32).is_ok());
        assert!(decode_typed_value(ValueRef::Integer(MAX_EXACT_F32_INT + 1), &stmt::Type::F32).is_err());
        assert!(decode_typed_value(ValueRef::Integer(MAX_EXACT_F64_INT), &stmt::Type::F64).is_ok());
        assert!(decode_typed_value(ValueRef::Integer(MAX_EXACT_F64_INT + 1), &stmt::Type::F64).is_err());
        assert!(matches!(decode_typed_value(ValueRef::Integer(-7), &stmt::Type::F64), Ok(stmt::Value::F64(v)) if (v + 7.0).abs() < f64::EPSILON));
        assert!(matches!(decode_typed_value(ValueRef::Blob(uid.as_bytes()), &stmt::Type::Uuid), Ok(stmt::Value::Uuid(u)) if u == uid));
        assert!(matches!(decode_typed_value(ValueRef::Text(uid.to_string().as_bytes()), &stmt::Type::Uuid), Ok(stmt::Value::Uuid(u)) if u == uid));
        assert!(decode_typed_value(ValueRef::Text(&[0xff]), &stmt::Type::String).is_err());
        assert!(decode_inferred_value(ValueRef::Text(&[0xff])).is_err());
    }

    #[test]
    fn map_rusqlite_error_classifies_readonly_and_other_errors() {
        let ro = rusqlite::Error::SqliteFailure(rusqlite::ffi::Error { code: rusqlite::ErrorCode::ReadOnly, extended_code: 8 }, None);
        let ro_ext = rusqlite::Error::SqliteFailure(rusqlite::ffi::Error { code: rusqlite::ErrorCode::Unknown, extended_code: 8 | (4 << 8) }, None);
        let other = rusqlite::Error::SqliteFailure(rusqlite::ffi::Error { code: rusqlite::ErrorCode::ConstraintViolation, extended_code: 19 }, None);
        assert!(map_rusqlite_error(ro).is_read_only_transaction());
        assert!(map_rusqlite_error(ro_ext).is_read_only_transaction());
        assert!(map_rusqlite_error(other).is_driver_operation_failed());
    }
}
