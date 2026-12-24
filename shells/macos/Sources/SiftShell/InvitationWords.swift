import Foundation

/// FR-45's words and times, apart from the view that draws them so they can be tested with no
/// core and no window.
///
/// The layer hands over values and a state, never a sentence: which words say it, and how a
/// time reads in this person's locale and zone, are this shell's (D-56).
enum InvitationWords {
    /// What the message is about its event.
    enum Kind {
        case request, update, cancellation
    }

    /// One of the event's times.
    enum Moment: Equatable {
        /// A point in time, shown where the person is.
        case instant(Date)
        /// A whole day, as its midnight **in UTC**. A date, not a time: it is the same day
        /// wherever it is read, so it is never moved into another zone.
        case day(Date)
        /// A clock reading, as though it were UTC, in a zone the message named without
        /// defining it — or in none, which means the clock wherever it is read.
        case clock(Date, zone: String?)
    }

    static func heading(_ kind: Kind) -> String {
        switch kind {
        case .request: return "Invitation"
        case .update: return "Updated invitation"
        case .cancellation: return "Cancelled event"
        }
    }

    /// The organizer: the address **beside** the name, never the name alone, because a display
    /// name is the sender's own claim about who they are (NFR-54).
    static func organizer(name: String?, address: String?) -> String? {
        switch (name, address) {
        case let (name?, address?): return "Organized by \(name) <\(address)>"
        case let (one?, nil), let (nil, one?): return "Organized by \(one)"
        case (nil, nil): return nil
        }
    }

    /// When the event is, in `zone` and `locale`. `nil` where the message states no start.
    static func when(
        start: Moment?, end: Moment?, repeats: Bool, zone: TimeZone = .current,
        locale: Locale = .current
    ) -> String? {
        guard let start else { return nil }
        let from = Reading(start, zone: zone)
        var words = from.words(to: from.date, locale: locale)
        if let end {
            let to = Reading(end, zone: zone)
            // One range where the two are read on the same clock, and each on its own otherwise.
            words =
                to.zone == from.zone && to.named == from.named && to.wholeDay == from.wholeDay
                ? from.words(to: to.date, locale: locale)
                : "\(words) \u{2013} \(to.words(to: to.date, locale: locale))"
        }
        return repeats ? "\(words), repeating" : words
    }

    /// A moment, and the clock it is read on.
    private struct Reading {
        let date: Date
        let zone: TimeZone
        /// The zone's name, where the time is shown as written rather than where the person is.
        var named: String?
        var wholeDay = false

        init(_ moment: Moment, zone: TimeZone) {
            let utc = TimeZone(secondsFromGMT: 0)!
            switch moment {
            case let .instant(date):
                (self.date, self.zone) = (date, zone)
            case let .day(date):
                (self.date, self.zone) = (date, utc)
                wholeDay = true
            case let .clock(date, name):
                if let name, let known = InvitationWords.zone(named: name),
                    let instant = InvitationWords.instant(of: date, in: known)
                {
                    (self.date, self.zone) = (instant, zone)
                } else {
                    (self.date, self.zone) = (date, utc)
                    named = name
                }
            }
        }

        func words(to end: Date, locale: Locale) -> String {
            let formatter = DateIntervalFormatter()
            formatter.locale = locale
            formatter.timeZone = zone
            formatter.dateStyle = .full
            formatter.timeStyle = wholeDay ? .none : .short
            let words = formatter.string(from: date, to: max(date, end))
            return named.map { "\(words) (\($0))" } ?? words
        }
    }

    /// The zone the platform's own database holds under exactly this name, and nothing looser:
    /// `TimeZone(identifier:)` also takes abbreviations, which name several zones at once.
    private static func zone(named name: String) -> TimeZone? {
        // The layer isolates every sender-controlled string (NFR-54); the marks are not the name.
        let bare = name.filter { $0 != "\u{2068}" && $0 != "\u{2069}" }
        return TimeZone.knownTimeZoneIdentifiers.contains(bare) ? TimeZone(identifier: bare) : nil
    }

    /// The instant a clock in `zone` shows what `date` shows in UTC.
    private static func instant(of date: Date, in zone: TimeZone) -> Date? {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(secondsFromGMT: 0)!
        let clock = calendar.dateComponents(
            [.year, .month, .day, .hour, .minute, .second], from: date)
        calendar.timeZone = zone
        return calendar.date(from: clock)
    }
}
