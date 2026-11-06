//! Shared terminal ownership fault and construction error handling.
use super::{DeviceFault, Error, types::Result};
use std::{cell::OnceCell, prelude::v1::*, rc::Rc, sync::Arc};
#[derive(Clone, Default)]
pub(super) struct Fault(Rc<OnceCell<Arc<DeviceFault>>>);
impl Fault {
    pub fn get(&self) -> Option<Arc<DeviceFault>> {
        self.0.get().cloned()
    }
    pub fn check(&self) -> Result<()> {
        self.get().map_or(Ok(()), |f| Err(Error::Terminal(f)))
    }
    pub fn record(&self, operation: &'static str, code: i32) -> Error {
        self.record_initial(operation, code, || None)
    }
    fn record_initial(
        &self,
        operation: &'static str,
        code: i32,
        detail: impl FnOnce() -> Option<String>,
    ) -> Error {
        let f = self.0.get_or_init(|| {
            Arc::new(DeviceFault {
                operation,
                code,
                detail: detail(),
            })
        });
        Error::Terminal(f.clone())
    }
    pub fn command(&self, operation: &'static str, code: i32) -> Result<()> {
        if code < 0 {
            Err(self.record(operation, code))
        } else {
            Ok(())
        }
    }
    pub fn command_with_detail(
        &self,
        operation: &'static str,
        code: i32,
        detail: impl FnOnce() -> String,
    ) -> Result<()> {
        if code < 0 {
            Err(self.record_initial(operation, code, || Some(detail())))
        } else {
            Ok(())
        }
    }
}
pub(super) fn sdk(operation: &'static str, code: i32) -> Result<()> {
    if code < 0 {
        Err(Error::Sdk(operation, code))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn first_failure_constructs_detail_once_and_keeps_it_through_later_errors() {
        let fault = Fault::default();
        let built = Cell::new(0);
        let detail = || {
            built.set(built.get() + 1);
            "region=3 command=17 width=1024 height=1".into()
        };
        fault.command_with_detail("success", 0, detail).unwrap();
        assert_eq!(built.get(), 0);
        let first = fault
            .command_with_detail("depth copy", -17, detail)
            .unwrap_err();
        assert_eq!(built.get(), 1);
        let Error::Terminal(first) = first else {
            panic!("terminal failure")
        };
        let later = fault
            .command_with_detail("later submission", -38, detail)
            .unwrap_err();
        assert_eq!(built.get(), 1);
        let Error::Terminal(later) = later else {
            panic!("terminal failure")
        };
        assert!(Arc::ptr_eq(&first, &later));
        assert_eq!((later.operation, later.code), ("depth copy", -17));
        assert_eq!(
            later.detail.as_deref(),
            Some("region=3 command=17 width=1024 height=1")
        );
        assert!(
            fault
                .check()
                .unwrap_err()
                .to_string()
                .contains("region=3 command=17")
        );
        let Error::Terminal(drain) = fault.record("drain", -99) else {
            panic!("terminal failure")
        };
        assert!(Arc::ptr_eq(&first, &drain));
    }

    #[test]
    fn an_earlier_failure_without_detail_still_owns_the_first_fault() {
        let fault = Fault::default();
        let Error::Terminal(first) = fault.record("original", -7) else {
            panic!("terminal failure")
        };
        let later = fault.command_with_detail("later", -8, || panic!("later detail must not run"));
        let Err(Error::Terminal(later)) = later else {
            panic!("terminal failure")
        };
        assert!(Arc::ptr_eq(&first, &later));
        assert!(later.detail.is_none());
    }
}
