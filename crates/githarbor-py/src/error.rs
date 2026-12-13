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

create_exception!(
    githarbor_rs,
    HeadMovedError,
    GitHarborError,
    "The head of the pull request is not `expected_head_sha`. `expected` and `actual` (None when \
     unknown) name both commits."
);

/// Set attributes on an exception.
fn with_attrs(err: PyErr, set: impl FnOnce(&Bound<'_, PyAny>) -> PyResult<()>) -> PyErr {
    Python::attach(|py| match set(err.value(py).as_any()) {
        Ok(()) => err,
        Err(failed) => failed,
    })
}

pub fn err_to_py(err: Error) -> PyErr {
    let message = err.to_string();
    match err {
        Error::HeadMoved { expected, actual } => {
            with_attrs(HeadMovedError::new_err(message), |e| {
                e.setattr("expected", expected)?;
                e.setattr("actual", actual)
            })
        }
        Error::Auth(msg) => AuthError::new_err(msg),
        Error::RateLimited { message, .. } => RateLimitError::new_err(message),
        Error::NotFound(msg) => NotFoundError::new_err(msg),
        Error::NotSupported { feature, forge } => {
            NotSupportedError::new_err(format!("feature '{feature}' is not supported by {forge}"))
        }
        Error::Validation(msg) | Error::InvalidUrl(msg) | Error::Diff(msg) => {
            ValidationError::new_err(msg)
        }
        _ => GitHarborError::new_err(message),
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
    m.add("HeadMovedError", py.get_type::<HeadMovedError>())?;
    Ok(())
}
