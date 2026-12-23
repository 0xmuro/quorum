// SPDX-License-Identifier: AGPL-3.0-only
//! Relay counters, with no address, room, ticket or name. Plain atomics, rendered as text on the
//! relay's loopback address.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

macro_rules! counters {
    ($($(#[$doc:meta])* $name:ident),* $(,)?) => {
        /// Relay counters.
        #[derive(Debug, Default)]
        pub struct Metrics {
            $($(#[$doc])* pub $name: AtomicU64,)*
        }

        impl Metrics {
            /// One `name value` line per counter.
            #[must_use]
            pub fn render(&self) -> String {
                let mut text = String::new();
                $(text.push_str(&format!("{} {}\n", stringify!($name), self.$name.load(Relaxed)));)*
                text
            }
        }
    };
}

counters! {
    /// Participants admitted.
    joined,
    /// Participants who left or were ended.
    left,
    /// Refused on the ticket before reading the offer.
    refused_gate,
    /// Refused for the attempt rate.
    rate_limited,
    /// Refused for size or shape before parsing.
    refused_size,
    /// Refused for certificate, reuse or ticket memory.
    refused_ticket,
    /// Refused: the library rejects the offer.
    refused_offer,
    /// Refused: not a participant's offer.
    refused_shape,
    /// Refused: room or thread full.
    refused_full,
    /// Library panics, each ending a connection.
    panics,
    /// Datagrams received and sent.
    datagrams_in,
    datagrams_out,
    bytes_out,
    /// Datagrams of no connection.
    stray,
    send_failed,
    /// Media packets received.
    packets_in,
    /// Media packets written into slots.
    packets_forwarded,
    /// Packets with a slot but no established connection.
    not_connected,
    /// Packets with a slot that failed to write.
    write_failed,
    /// Key frame requests sent to senders.
    key_requests,
    /// Slot layer switches.
    layer_switches,
    /// Paused slots, counted per plan.
    slots_paused,
    /// Data channel messages accepted, refused and sent.
    view_messages,
    view_refused,
    view_told,
    /// Connections ended for an unknown data channel.
    channels_refused,
    /// Stays renewed, renewals refused, and connections ended on ticket expiry.
    renewed,
    renew_refused,
    expired,
    /// With feature `count-allocs` (tests): allocations of a room thread's loop, and of the packet
    /// forwarding part.
    allocs_thread,
    allocs_forward,
    /// Rooms, connections and tickets, summed over threads as each last reported (every ten
    /// seconds).
    rooms,
    links,
    used_tickets,
}

/// Adds the change since the thread's last report to the total; storing the value would let an
/// empty thread zero the count of all.
pub(crate) fn report(gauge: &AtomicU64, last: &mut u64, now: u64) {
    if now >= *last {
        gauge.fetch_add(now - *last, Relaxed);
    } else {
        gauge.fetch_sub(*last - now, Relaxed);
    }
    *last = now;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_counts_of_the_threads_add_up() {
        let gauge = AtomicU64::new(0);
        let (mut one, mut other) = (0, 0);
        report(&gauge, &mut one, 2);
        report(&gauge, &mut other, 0);
        assert_eq!(gauge.load(Relaxed), 2);
        report(&gauge, &mut other, 3);
        report(&gauge, &mut one, 1);
        assert_eq!(gauge.load(Relaxed), 4);
        report(&gauge, &mut other, 5);
        assert_eq!(gauge.load(Relaxed), 6);
        report(&gauge, &mut one, 0);
        report(&gauge, &mut other, 0);
        assert_eq!(gauge.load(Relaxed), 0);
    }
}
