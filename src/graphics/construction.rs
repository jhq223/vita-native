//! Retry unsubmitted resource construction after actual GPU-owner retirement.
use super::{Error, types::Result};

fn physical_pressure(error: &Error) -> bool {
    use super::pressure::{Domain, exhausted};
    match error {
        Error::Allocation {
            domain: "physical MAIN",
            code,
            ..
        } => exhausted(Domain::Main, *code),
        Error::Allocation {
            domain: "physical CDRAM",
            code,
            ..
        } => exhausted(Domain::Cdram, *code),
        Error::Budget {
            domain: "physical MAIN" | "physical CDRAM",
            ..
        } => true,
        _ => false,
    }
}

pub(super) fn resource<T>(
    mut construct: impl FnMut() -> Result<T>,
    check: impl Fn() -> Result<()>,
    mut retire: impl FnMut() -> Result<bool>,
) -> Result<T> {
    check()?;
    loop {
        let result = construct();
        check()?;
        match result {
            Ok(resource) => return Ok(resource),
            Err(error) => {
                if !physical_pressure(&error) {
                    return Err(error);
                }
                let progress = retire()?;
                check()?;
                if !progress {
                    return Err(error);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
