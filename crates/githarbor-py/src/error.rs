use githarbor::Error;
use pyo3::create_exception;
use pyo3::exceptions::PyException;
use pyo3::prelude::*;

create_exception!(
    githarbor_rs,
    GitHarborError,
    PyException,
    "Base exception for all githarbor-rs errors."
);
create_exception!(
    githarbor_rs,
    AuthError,
    GitHarborError,
    "Authentication or permission error."
);
create_exception!(
    githarbor_rs,
    RateLimitError,
    GitHarborError,
    "API rate limit exceeded."
);
create_exception!(
    githarbor_rs,
    NotFoundError,
    GitHarborError,
    "Requested repository or resource was not found."
);
create_exception!(
    githarbor_rs,
    NotSupportedError,
    GitHarborError,
    "Operation is not supported by this forge."
);
create_exception!(
    githarbor_rs,
    ValidationError,
    GitHarborError,
    "Invalid request parameters or forge validation failure."
);

pub fn err_to_py(err: Error) -> PyErr {
    match err {
        Error::Auth(msg) => AuthError::new_err(msg),
        Error::RateLimited { message, .. } => RateLimitError::new_err(message),
        Error::NotFound(msg) => NotFoundError::new_err(msg),
        Error::NotSupported { feature, forge } => {
            NotSupportedError::new_err(format!("feature '{feature}' is not supported by {forge}"))
        }
        Error::Validation(msg) | Error::InvalidUrl(msg) | Error::Diff(msg) => {
            ValidationError::new_err(msg)
        }
        other => GitHarborError::new_err(other.to_string()),
    }
}

pub fn register_exceptions(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    m.add("GitHarborError", py.get_type::<GitHarborError>())?;
    m.add("AuthError", py.get_type::<AuthError>())?;
    m.add("RateLimitError", py.get_type::<RateLimitError>())?;
    m.add("NotFoundError", py.get_type::<NotFoundError>())?;
    m.add("NotSupportedError", py.get_type::<NotSupportedError>())?;
    m.add("ValidationError", py.get_type::<ValidationError>())?;
    Ok(())
}
