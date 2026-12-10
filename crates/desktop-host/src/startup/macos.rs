use super::*;
use objc2_service_management::{SMAppService, SMAppServiceStatus};

pub(super) fn supported() -> bool {
    objc2::available!(macos = 13.0)
}

pub(super) struct Registration;

impl Registration {
    pub fn new(_: PathBuf) -> io::Result<Self> {
        Ok(Self)
    }

    pub fn status(&self, _: bool) -> io::Result<(bool, bool)> {
        // Startup checks OS availability before invoking this macOS 13 API.
        let status = unsafe { SMAppService::mainAppService().status() };
        Ok((
            matches!(
                status,
                SMAppServiceStatus::Enabled | SMAppServiceStatus::RequiresApproval
            ),
            status == SMAppServiceStatus::RequiresApproval,
        ))
    }

    pub fn set(&self, enabled: bool) -> io::Result<()> {
        if self.status(false)?.0 == enabled {
            return Ok(());
        }
        // mainAppService takes no caller-controlled identifier or executable.
        let service = unsafe { SMAppService::mainAppService() };
        let result = if enabled {
            unsafe { service.registerAndReturnError() }
        } else {
            unsafe { service.unregisterAndReturnError() }
        };
        result.map_err(|_| {
            io::Error::other(
                "Could not change the inlark login item. Check Login Items in System Settings.",
            )
        })
    }
}

pub(crate) fn opened_at_login() -> bool {
    use objc2_foundation::NSAppleEventManager;
    // Read during applicationDidFinishLaunching, when the OpenApplication event is current.
    let event = NSAppleEventManager::sharedAppleEventManager().currentAppleEvent();
    event
        .filter(|e| e.eventID() == u32::from_be_bytes(*b"oapp"))
        .and_then(|e| e.paramDescriptorForKeyword(u32::from_be_bytes(*b"prdt")))
        .is_some_and(|property| property.enumCodeValue() == u32::from_be_bytes(*b"lgit"))
}
