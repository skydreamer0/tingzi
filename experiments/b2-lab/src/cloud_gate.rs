//! Preflight for *standalone* subscription dictation, not the native Claude client.
//! Call before opening audio input or a socket. This build ships no cloud transport.

use std::fmt;

/// Local readiness, not an HTTP result.
pub const STATUS_CODE: &str = "BLOCKED";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloudBlock {
    NoSupportedSubscriptionSpeechContract,
}

impl fmt::Display for CloudBlock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSupportedSubscriptionSpeechContract => {
                f.write_str("尚未確認可沿用 Claude 訂閱的第三方語音介面。未連線，未送出音訊。")
            }
        }
    }
}

/// A future transport needs both a documented streaming ASR contract and
/// entitlement for this client and billing model. A saved login is not a substitute.
pub fn preflight() -> Result<(), CloudBlock> {
    Err(CloudBlock::NoSupportedSubscriptionSpeechContract)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocked_before_start_without_invoking_transport() {
        let mut starts = 0;
        let result = preflight().map(|()| starts += 1);
        assert_eq!(
            result,
            Err(CloudBlock::NoSupportedSubscriptionSpeechContract)
        );
        assert_eq!(starts, 0);
        assert_eq!(STATUS_CODE, "BLOCKED");
    }
}
