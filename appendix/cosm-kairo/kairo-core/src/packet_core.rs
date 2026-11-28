//! Platform-neutral borrowed Ethernet frame boundary.
//!
//! No socket, DMA, allocator, or authority policy belongs here.  Adapters
//! provide the bytes and retain ownership of any buffer that backs the view.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EthernetFrameError {
    TooShort,
    EmptyPayload,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeEthernetFrame<'a> {
    pub destination_mac: [u8; 6],
    pub source_mac: [u8; 6],
    pub ethertype: u16,
    pub payload: &'a [u8],
}

impl<'a> NativeEthernetFrame<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, EthernetFrameError> {
        if bytes.len() < 14 {
            return Err(EthernetFrameError::TooShort);
        }
        if bytes.len() == 14 {
            return Err(EthernetFrameError::EmptyPayload);
        }
        let mut destination_mac = [0; 6];
        let mut source_mac = [0; 6];
        destination_mac.copy_from_slice(&bytes[..6]);
        source_mac.copy_from_slice(&bytes[6..12]);
        Ok(Self {
            destination_mac,
            source_mac,
            ethertype: u16::from_be_bytes([bytes[12], bytes[13]]),
            payload: &bytes[14..],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_without_copying_payload() {
        let bytes = [
            0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff, 0x88, 0xb5, 1,
            2, 3,
        ];
        let frame = NativeEthernetFrame::parse(&bytes).unwrap();
        assert_eq!(frame.ethertype, 0x88b5);
        assert_eq!(frame.payload, &[1, 2, 3]);
        assert_eq!(frame.source_mac, [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff]);
    }

    #[test]
    fn rejects_uninitialized_payload_boundary() {
        assert_eq!(
            NativeEthernetFrame::parse(&[0; 14]),
            Err(EthernetFrameError::EmptyPayload)
        );
    }
}
