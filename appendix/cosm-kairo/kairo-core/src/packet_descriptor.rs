//! Borrowed L2/L3/L4 packet descriptor for the shared processing core.

use crate::packet_core::{EthernetFrameError, NativeEthernetFrame};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

pub const ETHERTYPE_IPV4: u16 = 0x0800;
pub const ETHERTYPE_IPV6: u16 = 0x86DD;
pub const IPPROTO_TCP: u8 = 6;
pub const IPPROTO_UDP: u8 = 17;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketParseError {
    Ethernet(EthernetFrameError),
    UnsupportedEtherType,
    InvalidLength,
    UnsupportedFragment,
    UnsupportedExtension,
    InvalidTransport,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativePacketDescriptor {
    pub source_mac: [u8; 6],
    pub destination_mac: [u8; 6],
    pub ethertype: u16,
    pub network_protocol: u8,
    pub transport_protocol: u8,
    pub source_address: [u8; 16],
    pub destination_address: [u8; 16],
    pub source_port: u16,
    pub destination_port: u16,
    pub payload_offset: u16,
    pub payload_len: u16,
    pub flags: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BorrowedPacket<'a> {
    pub descriptor: NativePacketDescriptor,
    bytes: &'a [u8],
}

impl NativePacketDescriptor {
    /// Returns only the address observed in the packet. This never resolves a
    /// trusted identity or grants authority; callers must still use the
    /// existing Registry/Authority boundary for that decision.
    pub fn observed_source_ip(&self) -> Option<IpAddr> {
        match self.network_protocol {
            4 => Some(IpAddr::V4(Ipv4Addr::new(
                self.source_address[0],
                self.source_address[1],
                self.source_address[2],
                self.source_address[3],
            ))),
            6 => Some(IpAddr::V6(Ipv6Addr::from(self.source_address))),
            _ => None,
        }
    }

    pub fn observed_destination_ip(&self) -> Option<IpAddr> {
        match self.network_protocol {
            4 => Some(IpAddr::V4(Ipv4Addr::new(
                self.destination_address[0],
                self.destination_address[1],
                self.destination_address[2],
                self.destination_address[3],
            ))),
            6 => Some(IpAddr::V6(Ipv6Addr::from(self.destination_address))),
            _ => None,
        }
    }

    pub fn payload<'a>(&self, bytes: &'a [u8]) -> Result<&'a [u8], PacketParseError> {
        let start = usize::from(self.payload_offset);
        let end = start
            .checked_add(usize::from(self.payload_len))
            .ok_or(PacketParseError::InvalidLength)?;
        bytes.get(start..end).ok_or(PacketParseError::InvalidLength)
    }
}

impl<'a> BorrowedPacket<'a> {
    pub fn parse(frame: NativeEthernetFrame<'a>) -> Result<Self, PacketParseError> {
        let descriptor = match frame.ethertype {
            ETHERTYPE_IPV4 => parse_ipv4(frame)?,
            ETHERTYPE_IPV6 => parse_ipv6(frame)?,
            _ => return Err(PacketParseError::UnsupportedEtherType),
        };
        Ok(Self {
            descriptor,
            bytes: frame.payload,
        })
    }

    pub fn payload(&self) -> Result<&'a [u8], PacketParseError> {
        self.descriptor.payload(self.bytes)
    }
}

fn parse_ipv4(frame: NativeEthernetFrame<'_>) -> Result<NativePacketDescriptor, PacketParseError> {
    let ip = frame.payload;
    if ip.len() < 20 || ip[0] >> 4 != 4 {
        return Err(PacketParseError::InvalidLength);
    }
    let ihl = usize::from(ip[0] & 0x0f) * 4;
    if ihl < 20 || ip.len() < ihl {
        return Err(PacketParseError::InvalidLength);
    }
    let total = usize::from(u16::from_be_bytes([ip[2], ip[3]]));
    if total < ihl || total > ip.len() {
        return Err(PacketParseError::InvalidLength);
    }
    let fragment = u16::from_be_bytes([ip[6], ip[7]]);
    if fragment & 0x1fff != 0 || fragment & 0x2000 != 0 {
        return Err(PacketParseError::UnsupportedFragment);
    }
    let protocol = ip[9];
    let transport = &ip[ihl..total];
    let (source_port, destination_port, payload_offset) = parse_transport(transport, protocol)?;
    let mut source = [0; 16];
    let mut destination = [0; 16];
    source[..4].copy_from_slice(&ip[12..16]);
    destination[..4].copy_from_slice(&ip[16..20]);
    Ok(NativePacketDescriptor {
        source_mac: frame.source_mac,
        destination_mac: frame.destination_mac,
        ethertype: frame.ethertype,
        network_protocol: 4,
        transport_protocol: protocol,
        source_address: source,
        destination_address: destination,
        source_port,
        destination_port,
        payload_offset: (ihl + payload_offset) as u16,
        payload_len: (total - ihl - payload_offset) as u16,
        flags: 0,
    })
}

fn parse_ipv6(frame: NativeEthernetFrame<'_>) -> Result<NativePacketDescriptor, PacketParseError> {
    let ip = frame.payload;
    if ip.len() < 40 || ip[0] >> 4 != 6 {
        return Err(PacketParseError::InvalidLength);
    }
    let payload_len = usize::from(u16::from_be_bytes([ip[4], ip[5]]));
    if 40 + payload_len > ip.len() {
        return Err(PacketParseError::InvalidLength);
    }
    let next = ip[6];
    if matches!(next, 0 | 43 | 44 | 50 | 51 | 60) {
        return Err(if next == 44 {
            PacketParseError::UnsupportedFragment
        } else {
            PacketParseError::UnsupportedExtension
        });
    }
    let transport = &ip[40..40 + payload_len];
    let (source_port, destination_port, transport_payload_offset) =
        parse_transport(transport, next)?;
    let mut source = [0; 16];
    let mut destination = [0; 16];
    source.copy_from_slice(&ip[8..24]);
    destination.copy_from_slice(&ip[24..40]);
    Ok(NativePacketDescriptor {
        source_mac: frame.source_mac,
        destination_mac: frame.destination_mac,
        ethertype: frame.ethertype,
        network_protocol: 6,
        transport_protocol: next,
        source_address: source,
        destination_address: destination,
        source_port,
        destination_port,
        payload_offset: (40 + transport_payload_offset) as u16,
        payload_len: (payload_len - transport_payload_offset) as u16,
        flags: 0,
    })
}

fn parse_transport(transport: &[u8], protocol: u8) -> Result<(u16, u16, usize), PacketParseError> {
    match protocol {
        IPPROTO_TCP | IPPROTO_UDP => {
            if transport.len() < 8 {
                return Err(PacketParseError::InvalidTransport);
            }
            let offset = if protocol == IPPROTO_TCP {
                let words = usize::from(transport[12] >> 4);
                let bytes = words * 4;
                if bytes < 20 || bytes > transport.len() {
                    return Err(PacketParseError::InvalidTransport);
                }
                bytes
            } else {
                8
            };
            Ok((
                u16::from_be_bytes([transport[0], transport[1]]),
                u16::from_be_bytes([transport[2], transport[3]]),
                offset,
            ))
        }
        _ => Ok((0, 0, 0)),
    }
}

const _: () = {
    assert!(core::mem::size_of::<NativePacketDescriptor>() == 58);
    assert!(core::mem::align_of::<NativePacketDescriptor>() == 2);
};

#[cfg(test)]
mod tests {
    use super::*;

    fn ethernet(ethertype: u16, payload: &[u8]) -> Vec<u8> {
        let mut frame = vec![0; 14];
        frame[0..6].copy_from_slice(&[1, 2, 3, 4, 5, 6]);
        frame[6..12].copy_from_slice(&[7, 8, 9, 10, 11, 12]);
        frame[12..14].copy_from_slice(&ethertype.to_be_bytes());
        frame.extend_from_slice(payload);
        frame
    }

    #[test]
    fn parses_ipv4_udp_without_payload_copy() {
        let mut ip = vec![0; 20 + 8 + 3];
        ip[0] = 0x45;
        let ip_len = ip.len() as u16;
        ip[2..4].copy_from_slice(&ip_len.to_be_bytes());
        ip[8] = 64;
        ip[9] = IPPROTO_UDP;
        ip[12..16].copy_from_slice(&[192, 0, 2, 1]);
        ip[16..20].copy_from_slice(&[192, 0, 2, 2]);
        ip[20..22].copy_from_slice(&1234u16.to_be_bytes());
        ip[22..24].copy_from_slice(&5678u16.to_be_bytes());
        ip[24..26].copy_from_slice(&11u16.to_be_bytes());
        ip[28..31].copy_from_slice(&[9, 8, 7]);
        let bytes = ethernet(ETHERTYPE_IPV4, &ip);
        let ethernet = NativeEthernetFrame::parse(&bytes).unwrap();
        let packet = BorrowedPacket::parse(ethernet).unwrap();
        assert_eq!(packet.descriptor.source_port, 1234);
        assert_eq!(packet.descriptor.destination_port, 5678);
        assert_eq!(
            packet.descriptor.observed_source_ip(),
            Some("192.0.2.1".parse().unwrap())
        );
        assert_eq!(
            packet.descriptor.observed_destination_ip(),
            Some("192.0.2.2".parse().unwrap())
        );
        assert_eq!(packet.payload().unwrap(), &[9, 8, 7]);
    }

    #[test]
    fn rejects_ipv6_fragment() {
        let mut ip = vec![0; 48];
        ip[0] = 0x60;
        ip[4..6].copy_from_slice(&8u16.to_be_bytes());
        ip[6] = 44;
        let bytes = ethernet(ETHERTYPE_IPV6, &ip);
        let ethernet = NativeEthernetFrame::parse(&bytes).unwrap();
        assert_eq!(
            BorrowedPacket::parse(ethernet),
            Err(PacketParseError::UnsupportedFragment)
        );
    }
}
