import CryptoKit
import CSift
import Darwin
import Foundation
import Network

/// D-14's reading of one `NWPath` — facts only, for the layer to resolve a tier from.
enum NetworkReport {
    static func conditions(of path: NWPath) -> SiftNetworkConditions {
        let reachability: UInt32
        switch path.status {
        case .satisfied: reachability = UInt32(SIFT_REACH_ONLINE)
        // A path that exists once something brings it up — an on-demand VPN, say.
        case .requiresConnection: reachability = UInt32(SIFT_REACH_LIMITED)
        default: reachability = UInt32(SIFT_REACH_OFFLINE)
        }

        let link: UInt32
        if path.usesInterfaceType(.wiredEthernet) {
            link = UInt32(SIFT_LINK_WIRED)
        } else if path.usesInterfaceType(.wifi) {
            link = UInt32(SIFT_LINK_WIFI)
        } else if path.usesInterfaceType(.cellular) {
            link = UInt32(SIFT_LINK_CELLULAR)
        } else {
            link = UInt32(SIFT_LINK_UNKNOWN)
        }

        // **The platform's answer, never a guess of ours.** `isExpensive` is how the system
        // marks cellular and personal-hotspot paths, so it is metered where it says so. Where
        // it does not, *not metered* is believed only for a wired or wifi link — the
        // platform's resolution for a link it can classify — and every other link stays
        // unknown, which D-14 and NFR-30 turn into Conservative. A wifi network the platform
        // misjudges is corrected by marking it Low Data Mode, which arrives as constrained.
        let metered: UInt32
        if path.isExpensive {
            metered = UInt32(SIFT_METERED_YES)
        } else if link == UInt32(SIFT_LINK_WIRED) || link == UInt32(SIFT_LINK_WIFI) {
            metered = UInt32(SIFT_METERED_NO)
        } else {
            metered = UInt32(SIFT_METERED_UNKNOWN)
        }

        // The identity is attached by `report`, which owns the string it points to.
        return SiftNetworkConditions(
            reachability: reachability,
            link: link,
            metered: metered,
            constrained: path.isConstrained ? 1 : 0,
            network_identity: SiftStr(ptr: nil, len: 0))
    }

    /// Hand the layer one path: its facts, and its identity where one can be read.
    static func report(_ path: NWPath, to app: OpaquePointer) {
        var conditions = conditions(of: path)
        // Read only for a usable path: with none there is no gateway, and no override applies.
        var known = path.status == .satisfied ? identity(of: path) ?? "" : ""
        known.withUTF8 { bytes in
            conditions.network_identity = SiftStr(ptr: bytes.baseAddress, len: bytes.count)
            _ = sift_set_network_conditions(UnsafeMutablePointer(app), conditions)
        }
    }

    /// D-14's network identity on macOS, for FR-35's override: a digest of the default
    /// gateway's link-layer address, or nil where none can be read.
    ///
    /// **Permission-free by choice.** The identity macOS does offer — the wifi network's name —
    /// sits behind a location permission a mail client should not ask for. The gateway's
    /// hardware address is in the system's own neighbour table, readable without one, and it
    /// is what the user means by "this network": the same router at home is the same answer
    /// on wifi or wired, and two cafés that both hand out `192.168.1.1` are not, which an
    /// identity built from addresses alone would have confused. Digested so the stored value
    /// is opaque rather than a hardware address; the registry it is stored in is sealed
    /// either way. IPv4 gateways only — a path with none offers no override.
    static func identity(of path: NWPath) -> String? {
        for gateway in path.gateways {
            guard case let .hostPort(host, _) = gateway, case let .ipv4(address) = host,
                let hardware = linkLayerAddress(of: address)
            else { continue }
            let digest = SHA256.hash(data: Data("sift-network-identity-v1:".utf8) + hardware)
            return digest.map { String(format: "%02x", $0) }.joined()
        }
        return nil
    }

    /// The link-layer address the system's neighbour table holds for `gateway`, read through
    /// the routing sysctl. Nil where it has no complete entry.
    private static func linkLayerAddress(of gateway: IPv4Address) -> [UInt8]? {
        var mib: [Int32] = [CTL_NET, PF_ROUTE, 0, AF_INET, NET_RT_FLAGS, RTF_LLINFO]
        var length = 0
        guard sysctl(&mib, UInt32(mib.count), nil, &length, nil, 0) == 0, length > 0 else {
            return nil
        }
        var table = [UInt8](repeating: 0, count: length)
        guard sysctl(&mib, UInt32(mib.count), &table, &length, nil, 0) == 0 else { return nil }
        let wanted = [UInt8](gateway.rawValue)
        return table.withUnsafeBytes { raw -> [UInt8]? in
            let header = MemoryLayout<rt_msghdr>.size
            var offset = 0
            while offset + header <= length {
                let message = raw.loadUnaligned(fromByteOffset: offset, as: rt_msghdr.self)
                let size = Int(message.rtm_msglen)
                guard size > 0, offset + size <= length else { return nil }
                let end = offset + size
                let inet = offset + header
                offset = end
                guard inet + MemoryLayout<sockaddr_in>.size <= end else { continue }
                let address = raw.loadUnaligned(fromByteOffset: inet, as: sockaddr_in.self)
                guard address.sin_family == sa_family_t(AF_INET) else { continue }
                var held = address.sin_addr
                guard withUnsafeBytes(of: &held, { [UInt8]($0) }) == wanted else { continue }
                // The link-layer address follows, padded to four bytes as the kernel lays it.
                let link = inet + max(Int(address.sin_len), MemoryLayout<UInt32>.size)
                guard link + 8 <= end else { return nil }
                let entry = raw.loadUnaligned(fromByteOffset: link, as: sockaddr_dl.self)
                guard entry.sdl_family == sa_family_t(AF_LINK), entry.sdl_alen == 6 else {
                    return nil
                }
                let start = link + 8 + Int(entry.sdl_nlen)
                guard start + 6 <= end else { return nil }
                let hardware = [UInt8](raw[start..<(start + 6)])
                return hardware.allSatisfy { $0 == 0 } ? nil : hardware
            }
            return nil
        }
    }

    /// D-58's tier, in the words a person reads.
    static func words(forTier tier: UInt32) -> String {
        switch tier {
        case UInt32(SIFT_TIER_UNRESTRICTED): return "Unrestricted — unmetered network"
        case UInt32(SIFT_TIER_CONSERVATIVE):
            return "Conservative — metered or unknown network; bodies are fetched when opened"
        case UInt32(SIFT_TIER_MINIMAL):
            return "Minimal — metered or Low Data Mode; the inbox is checked every 15 minutes"
        case UInt32(SIFT_TIER_OFFLINE_PORTAL):
            return "Offline — the network is asking you to sign in to it"
        case UInt32(SIFT_TIER_OFFLINE_NO_PATH): return "Offline — no network connection"
        case UInt32(SIFT_TIER_PAUSED): return "Paused"
        default: return "Unknown"
        }
    }
}
