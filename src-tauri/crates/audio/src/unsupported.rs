use crate::{ActiveCapture, CaptureError, CaptureHandler};

pub fn start(_handler: CaptureHandler) -> Result<Box<dyn ActiveCapture>, CaptureError> {
    Err(CaptureError::Unsupported)
}

#[cfg(test)]
mod tests {
    #[test]
    fn reports_unsupported_instead_of_capturing_something_else() {
        let result = crate::start_system_capture(Box::new(|_| panic!("no audio expected")));
        assert!(matches!(result, Err(crate::CaptureError::Unsupported)));
        assert!(!crate::is_supported());
    }
}
