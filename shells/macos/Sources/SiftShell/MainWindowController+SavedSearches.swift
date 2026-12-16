import AppKit
import CSift

/// FR-44: a window in a smart folder, and the search it can keep as one.
extension MainWindowController {
    /// The smart folder this window's search is running in, if it is in one.
    var savedShown: Int64? {
        if case .saved(let id, _, _, _, _) = narrowed { return id }
        return nil
    }

    /// Whether this window is already in `search` as it is now kept: the same smart folder,
    /// last run with the same query and scope. What the field holds is not asked — a person
    /// may have refined the search in it, and that refinement is theirs to keep.
    func isShowing(_ search: SavedSearch) -> Bool {
        guard case .saved(let id, _, let query, let account, let folder) = narrowed else {
            return false
        }
        return id == search.id && query == search.query && account.same(as: search.account)
            && folder == search.folder
    }

    /// FR-44: a smart folder was chosen. Its query goes in the field, where it can be seen and
    /// changed, and runs with its own scope — the search typing it would have run (D-130).
    func show(saved search: SavedSearch) {
        // Selected again by a reload, or renamed only: the results on screen are already its,
        // and so is anything typed over its query since.
        let running = isShowing(search)
        narrowed = .saved(
            id: search.id, name: search.name, query: search.query, account: search.account,
            folder: search.folder)
        guard !running else { return }
        searchField.stringValue = search.query
        runSearch()
    }

    /// What `search.save` keeps: the query in the field and the scope it is running in, or
    /// `nil` where the field is empty.
    var searchToSave: (query: String, account: SiftId, folder: Int64)? {
        let query = searchField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !query.isEmpty else { return nil }
        return switch narrowed {
        case .none: (query, .zero, 0)
        case .account: (query, account, 0)
        case .folder: (query, account, folder)
        case .saved(_, _, _, let account, let folder): (query, account, folder)
        }
    }

    /// The smart folder the sidebar has selected — what edit and remove act on.
    var selectedSavedSearch: SavedSearch? { sidebar.selectedSearch }

    /// Smart folders were saved, edited, moved or removed, in this window or another. The one
    /// this window is in runs again only where *it* was edited — its kept query or scope is not
    /// what this window last ran — so saving a refined search from inside it, or any change to
    /// another smart folder, leaves the field and its results as they are. One removed is left.
    func savedSearchesChanged() {
        sidebar.reload(app: app)
        guard let id = savedShown else { return }
        if let search = SavedSearch.all(app: app).first(where: { $0.id == id }) {
            show(saved: search)
        } else {
            narrowed = .none
        }
    }
}
