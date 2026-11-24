import Combine
import UnpeelShared
import XCTest
@testable import UnpeelNative

/// #91: in a pane group, the AGENTS chip marks the agent in the focused pane,
/// while the selection (PROJECTS, folder washes, EXPLORER, Git History) stays
/// on the group's representative.
@MainActor
final class AgentsFocusedPaneHighlightTests: XCTestCase {
    func testFocusInTheRepresentativeChipsOnlyItsAgentsRow() throws {
        let pane = try PaneFixture()
        pane.focus("lead")

        pane.expectAgentsChip(on: "lead")
        pane.expectSelection(on: "lead")
    }

    func testMovingFocusBetweenGroupPanesMovesTheChip() throws {
        let pane = try PaneFixture()
        pane.focus("lead")

        pane.focus("helper")
        pane.expectAgentsChip(on: "helper")
        pane.expectSelection(on: "lead")

        pane.focus("lead")
        pane.expectAgentsChip(on: "lead")
        pane.expectSelection(on: "lead")
    }

    func testPressingAMemberRowFocusesItsPaneAndNeverChipsTheRepresentative() throws {
        for start in ["lead", "other"] {
            let pane = try PaneFixture()
            pane.focus("lead")
            pane.store.selectedSessionID = start
            let leadValues = pane.recordAgentsChip(of: "lead")

            pane.pressAgentsRow("helper")

            pane.expectFocusRequest(for: "helper", "from \(start)")
            pane.expectAgentsChip(on: "helper")
            pane.expectSelection(on: "lead")
            // The pane mounts focused and consumes the request.
            pane.landFocusRequest()
            pane.expectAgentsChip(on: "helper")
            pane.expectSelection(on: "lead")
            XCTAssertFalse(leadValues.values.contains(true), "from \(start): \(leadValues.values)")
        }
    }

    func testPressingTheRepresentativeRowFocusesItsPane() throws {
        let pane = try PaneFixture()
        pane.focus("helper")

        pane.pressAgentsRow("lead")

        pane.expectFocusRequest(for: "lead")
        pane.expectAgentsChip(on: "lead")
        pane.landFocusRequest()
        pane.expectAgentsChip(on: "lead")
        pane.expectSelection(on: "lead")
    }

    func testPressingTheRepresentativeRowFromAProjectPanelPaneFocusesItsPane() throws {
        let pane = try PaneFixture()
        pane.focus("helper")
        // A panel pane took focus: the chip stayed on the group's member.
        pane.store.clearActiveTerminalPane()
        pane.store.setFocusedSoloSession("other")
        pane.expectAgentsChip(on: "helper")

        pane.pressAgentsRow("lead")

        pane.expectFocusRequest(for: "lead")
        pane.expectAgentsChip(on: "lead")
        pane.landFocusRequest()
        pane.expectAgentsChip(on: "lead")
        pane.expectSelection(on: "lead")
    }

    func testAProjectsClickOnTheGroupRowLeavesFocusOnTheMember() throws {
        let pane = try PaneFixture()
        pane.focus("helper")

        pane.store.selectedSessionID = "lead"

        XCTAssertNil(pane.store.terminalPaneFocusRequest)
        XCTAssertEqual(pane.store.activeTerminalPane?.sessionID, "helper")
        pane.expectAgentsChip(on: "helper")
        pane.expectSelection(on: "lead")
    }

    func testAFocusedPaneWithoutAnAgentMarksNoAgentsRow() throws {
        // A plain shell: its Session has no AGENTS row to mark.
        let shell = try PaneFixture(members: ["helper", "shell"])
        shell.focus("helper")
        shell.focus("shell")
        shell.expectAgentsChip(on: "shell")
        shell.expectSelection(on: "lead")

        let launcher = try PaneFixture()
        launcher.focus("helper")
        let launcherPane = try launcher.store.paneLayoutController.mutate {
            try $0.insertLauncher(projectID: "p", splitting: launcher.paneID(of: "lead"), edge: .down)
        }
        launcher.store.setActiveTerminalPane(
            groupID: launcherPane.groupID, paneID: launcherPane.paneID, sessionID: nil
        )
        launcher.expectAgentsChip(on: nil)
        launcher.expectSelection(on: "lead")

        let preview = try PaneFixture()
        preview.focus("helper")
        let previewPane = try preview.store.paneLayoutController.mutate {
            try $0.insertMarkdownPreview(path: "/fixture/p/README.md", beside: "lead", at: .down)
        }
        preview.store.setActiveTerminalPane(
            groupID: previewPane.groupID, paneID: previewPane.paneID, sessionID: nil
        )
        preview.expectAgentsChip(on: nil)
        preview.expectSelection(on: "lead")
    }

    func testAPaneTileClickMarksTheMemberBeforeItsPaneMounts() throws {
        let pane = try PaneFixture()
        pane.store.selectedSessionID = "other"

        pane.store.requestTerminalPaneFocus(representativeSessionID: "lead", sessionID: "helper")

        pane.expectFocusRequest(for: "helper")
        pane.expectAgentsChip(on: "helper")
        pane.expectSelection(on: "lead")
    }

    func testTheChipFallsBackToTheSelectionWhenTheFocusedMemberLeaves() throws {
        let detached = try PaneFixture(members: ["helper", "shell"])
        detached.focus("helper")
        detached.store.detachTerminalPane(detached.paneID(of: "helper"))
        XCTAssertNotNil(detached.store.validatedPaneGroup(containingSession: "lead"))
        detached.expectAgentsChip(on: "lead")
        detached.expectSelection(on: "lead")

        let exited = try PaneFixture(members: ["helper", "shell"])
        exited.focus("helper")
        exited.store.projectRemoteScope(snapshot: PaneFixture.snapshot(exiting: "helper"))
        exited.expectAgentsChip(on: "lead")
        exited.expectSelection(on: "lead")
    }

    func testTheChipFallsBackToTheSelectionWhenTheGroupDissolves() throws {
        let detached = try PaneFixture()
        detached.focus("helper")
        detached.store.detachTerminalPane(detached.paneID(of: "helper"))
        XCTAssertNil(detached.store.validatedPaneGroup(containingSession: "lead"))
        detached.expectAgentsChip(on: "lead")
        detached.expectSelection(on: "lead")

        let closed = try PaneFixture()
        closed.focus("helper")
        closed.store.closeTerminalPaneGroup(closed.groupID)
        closed.expectAgentsChip(on: "lead")
        closed.expectSelection(on: "lead")

        // The focused member exits and the Host's next snapshot lists it so.
        let exited = try PaneFixture()
        exited.focus("helper")
        exited.store.projectRemoteScope(snapshot: PaneFixture.snapshot(exiting: "helper"))
        XCTAssertNil(exited.store.validatedPaneGroup(containingSession: "lead"))
        exited.expectAgentsChip(on: "lead")
        exited.expectSelection(on: "lead")
    }

    func testOutsideAPaneGroupTheChipFollowsTheSelection() throws {
        let pane = try PaneFixture()
        pane.focus("helper")

        // A solo Session shows: its container clears the group's focus.
        pane.store.selectedSessionID = "other"
        pane.store.clearActiveTerminalPane()
        pane.store.setFocusedSoloSession("other")
        pane.expectAgentsChip(on: "other")
        pane.expectSelection(on: "other")

        // A right-hand project-panel pane taking focus moves neither chip.
        pane.store.setFocusedSoloSession("shell")
        pane.expectAgentsChip(on: "other")
        pane.expectSelection(on: "other")

        pane.store.selectedSessionID = "lead"
        pane.expectAgentsChip(on: "lead")
        pane.store.setFocusedSoloSession("shell")
        pane.expectAgentsChip(on: "lead")
        pane.expectSelection(on: "lead")
    }

    func testFocusingAProjectPanelPaneLeavesTheChipOnTheGroupsAgent() throws {
        let pane = try PaneFixture()
        pane.focus("helper")
        let helperValues = pane.recordAgentsChip(of: "helper")

        // A panel pane's container has no group: activating it clears the
        // group's focused pane and records itself as the focused solo pane.
        pane.store.clearActiveTerminalPane()
        pane.store.setFocusedSoloSession("other")
        pane.expectAgentsChip(on: "helper")
        // So does a panel member mounting, and any later re-resolve.
        pane.store.clearActiveTerminalPane()
        pane.store.selectedSessionID = "lead"
        pane.expectAgentsChip(on: "helper")
        pane.expectSelection(on: "lead")
        XCTAssertEqual(helperValues.values, [], "the chip never moved")

        // Back into the group, focus decides again.
        pane.focus("lead")
        pane.expectAgentsChip(on: "lead")
    }

    func testDeactivationSettingsAndAllRecentLeaveTheChipInPlace() throws {
        let pane = try PaneFixture()
        pane.focus("helper")
        let helperValues = pane.recordAgentsChip(of: "helper")

        NotificationCenter.default.post(name: NSApplication.didResignActiveNotification, object: NSApp)
        RunLoop.main.run(until: Date().addingTimeInterval(0.02))
        pane.expectAgentsChip(on: "helper")
        NotificationCenter.default.post(name: NSApplication.didBecomeActiveNotification, object: NSApp)
        RunLoop.main.run(until: Date().addingTimeInterval(0.02))

        pane.store.openSettings()
        pane.expectAgentsChip(on: "helper")
        pane.store.closeSettings()

        pane.store.recentActivityVisible = true
        pane.expectAgentsChip(on: "helper")
        pane.store.recentActivityVisible = false

        pane.expectAgentsChip(on: "helper")
        pane.expectSelection(on: "lead")
        XCTAssertEqual(helperValues.values, [], "the chip never blinked")
    }

    func testInAPooledWorkspaceTheChipFollowsTheFocusedPaneToo() throws {
        let pane = try PaneFixture(store: PaneFixture.pooledWorkspaceStore())
        XCTAssertNotEqual(pane.store.selectedHostScope, .local)
        pane.focus("lead")
        pane.expectAgentsChip(on: "lead")

        pane.focus("helper")
        pane.expectAgentsChip(on: "helper")
        pane.expectSelection(on: "lead")

        pane.pressAgentsRow("lead")
        pane.expectFocusRequest(for: "lead")
        pane.expectAgentsChip(on: "lead")
        pane.landFocusRequest()

        let leadValues = pane.recordAgentsChip(of: "lead")
        pane.pressAgentsRow("helper")
        pane.expectFocusRequest(for: "helper")
        pane.expectAgentsChip(on: "helper")
        pane.landFocusRequest()
        pane.expectAgentsChip(on: "helper")
        pane.expectSelection(on: "lead")
        XCTAssertEqual(leadValues.values, [false])

        pane.store.selectedSessionID = "lead"
        XCTAssertNil(pane.store.terminalPaneFocusRequest)
        pane.expectAgentsChip(on: "helper")
    }

    func testAFocusChangePublishesOnlyTheTwoAgentsTokens() throws {
        let pane = try PaneFixture(members: ["helper", "shell"])
        pane.focus("lead")
        let rowsBefore = pane.agentsRowStates()
        var storePublishes = 0
        var layoutPublishes = 0
        var selectionPublishes = 0
        var tokenPublishes: [String: Int] = [:]
        var cancellables = Set<AnyCancellable>()
        pane.store.objectWillChange.sink { storePublishes += 1 }.store(in: &cancellables)
        pane.store.paneLayoutController.objectWillChange
            .sink { layoutPublishes += 1 }.store(in: &cancellables)
        pane.store.sessionSelection.objectWillChange
            .sink { selectionPublishes += 1 }.store(in: &cancellables)
        for id in PaneFixture.ids {
            pane.agentsToken(id).objectWillChange
                .sink { tokenPublishes["AGENTS \(id)", default: 0] += 1 }.store(in: &cancellables)
            pane.projectsToken(id).objectWillChange
                .sink { tokenPublishes["PROJECTS \(id)", default: 0] += 1 }.store(in: &cancellables)
        }

        pane.focus("helper")

        XCTAssertEqual(layoutPublishes, 1, "the focused pane itself")
        XCTAssertEqual(storePublishes, layoutPublishes, "the store only forwards the layout")
        XCTAssertEqual(selectionPublishes, 0, "selection observers stay asleep")
        XCTAssertEqual(tokenPublishes, ["AGENTS lead": 1, "AGENTS helper": 1])
        XCTAssertEqual(pane.agentsRowStates(), rowsBefore, "no AGENTS row rebuilds")
        pane.expectAgentsChip(on: "helper")
    }
}

/// Every value a token takes after recording starts.
@MainActor
private final class TokenRecording {
    private(set) var values: [Bool] = []
    private var cancellable: AnyCancellable?

    init(_ token: SessionSelectionRowState) {
        cancellable = token.$isSelected.dropFirst().sink { [weak self] in
            self?.values.append($0)
        }
    }
}

/// A fixture store with `lead` and `helper` in one pane group, `lead`
/// selected, and every row's tokens held the way mounted rows hold them.
@MainActor
private final class PaneFixture {
    static let snapshot = snapshot(exiting: nil)

    static func snapshot(exiting exitedID: String?) -> RemoteBootstrapSnapshot {
        RemoteBootstrapSnapshot(
            folders: [],
            projects: [
                RemoteProjectSummary(id: "p", name: "p", path: "/fixture/p", sortOrder: 0),
            ],
            presets: [],
            sessions: [
                ("lead", "claude"), ("helper", "claude"), ("shell", "zsh"), ("other", "claude"),
            ].map { id, command in
                summary(id, command: command, status: id == exitedID ? .exited : .running)
            },
            capturedAtUnixMs: exitedID == nil ? 1 : 2
        )
    }

    let store: UnpeelStore
    let groupID: String
    private let agentsTokens: [String: SessionSelectionRowState]
    private let projectsTokens: [String: SessionSelectionRowState]

    init(
        members: [String] = ["helper"],
        store: UnpeelStore? = nil,
        file: StaticString = #filePath,
        line: UInt = #line
    ) throws {
        let store = store ?? UnpeelStore.sidebarFixture(
            snapshot: Self.snapshot, expandedProjectIDs: ["p"]
        )
        self.store = store
        let location = try store.paneLayoutController.mutate {
            try $0.createGroup(representativeSessionID: "lead", adding: members[0], at: .right)
        }
        for member in members.dropFirst() {
            try store.paneLayoutController.mutate {
                _ = try $0.insertSession(member, splitting: location.paneID, edge: .down)
            }
        }
        groupID = location.groupID
        agentsTokens = Dictionary(uniqueKeysWithValues: Self.ids.map {
            ($0, store.sessionSelection.agentsRowState(for: $0))
        })
        projectsTokens = Dictionary(uniqueKeysWithValues: Self.ids.map {
            ($0, store.sessionSelection.rowState(for: $0))
        })
        store.selectedSessionID = "lead"
        XCTAssertNotNil(
            store.validatedPaneGroup(containingSession: "lead"),
            "the fixture group validates", file: file, line: line
        )
    }

    static let ids = ["lead", "helper", "shell", "other"]

    /// A scoped local workspace (not this instance's home) serving the
    /// fixture snapshot from the workspace pool.
    static func pooledWorkspaceStore() -> UnpeelStore {
        let store = UnpeelStore.sidebarFixture(
            snapshot: RemoteBootstrapSnapshot(
                folders: [], projects: [], presets: [], sessions: [], capturedAtUnixMs: 1
            ),
            expandedProjectIDs: []
        )
        let home = UnpeelWorkspaceRegistry.normalizePath(
            LaunchConfig.unpeelDir.appendingPathComponent("agents-focus-pooled").path
        )
        store.selectLocalWorkspace(home: home, name: "Pooled")
        store.remoteHostRuntime.holdSnapshotForTesting(snapshot)
        store.projectRemoteScope(snapshot: snapshot)
        return store
    }

    func paneID(of sessionID: String) -> String {
        store.paneLayoutState.location(ofSession: sessionID)!.paneID
    }

    func agentsToken(_ sessionID: String) -> SessionSelectionRowState {
        agentsTokens[sessionID]!
    }

    func projectsToken(_ sessionID: String) -> SessionSelectionRowState {
        projectsTokens[sessionID]!
    }

    /// What each AGENTS row's host hands its equatable row.
    func agentsRowStates() -> [AgentsSessionRowState?] {
        Self.ids.map { id in
            AgentsSessionRowState(store: store, item: GlobalActivityMenuItem(
                workspaceKey: store.currentScopeWorkspaceKey,
                workspaceName: "w",
                workspaceTint: .none,
                session: WorkspaceActivityMenuSession(
                    sessionID: id, projectID: "p", title: id, command: "claude",
                    projectPath: "/fixture/p", status: "Idle", alertBody: nil
                )
            ))
        }
    }

    /// The path a click into a group pane takes (`activatePane`).
    func focus(_ sessionID: String) {
        store.setActiveTerminalPane(
            groupID: groupID, paneID: paneID(of: sessionID), sessionID: sessionID
        )
    }

    /// What `AgentsSectionPanel`'s row press runs.
    func pressAgentsRow(_ sessionID: String) {
        store.revealGlobalActivitySession(
            workspaceKey: store.currentScopeWorkspaceKey, sessionID: sessionID
        )
    }

    func recordAgentsChip(of sessionID: String) -> TokenRecording {
        TokenRecording(agentsToken(sessionID))
    }

    func expectFocusRequest(
        for sessionID: String,
        _ message: String = "",
        file: StaticString = #filePath,
        line: UInt = #line
    ) {
        let request = store.terminalPaneFocusRequest
        XCTAssertEqual(request?.sessionID, sessionID, message, file: file, line: line)
        XCTAssertEqual(request?.paneID, paneID(of: sessionID), message, file: file, line: line)
    }

    /// The mounted group's `focusRequestedPane`: activate, then consume.
    func landFocusRequest(file: StaticString = #filePath, line: UInt = #line) {
        guard let request = store.terminalPaneFocusRequest else {
            return XCTFail("no focus request", file: file, line: line)
        }
        store.setActiveTerminalPane(
            groupID: request.groupID, paneID: request.paneID, sessionID: request.sessionID
        )
        XCTAssertTrue(store.consumeTerminalPaneFocus(request), file: file, line: line)
    }

    /// Only `sessionID`'s AGENTS row wears the chip (nil: none does).
    func expectAgentsChip(
        on sessionID: String?,
        file: StaticString = #filePath,
        line: UInt = #line
    ) {
        for id in Self.ids {
            XCTAssertEqual(
                agentsTokens[id]?.isSelected, id == sessionID,
                "AGENTS \(id)", file: file, line: line
            )
            XCTAssertEqual(
                store.sessionSelection.agentsRowState(for: id).isSelected, id == sessionID,
                "AGENTS lookup \(id)", file: file, line: line
            )
        }
    }

    /// The selection and the PROJECTS chip sit on `sessionID` alone.
    func expectSelection(
        on sessionID: String,
        file: StaticString = #filePath,
        line: UInt = #line
    ) {
        XCTAssertEqual(store.selectedSessionID, sessionID, file: file, line: line)
        XCTAssertEqual(store.sessionSelection.sessionID, sessionID, file: file, line: line)
        for id in Self.ids {
            XCTAssertEqual(
                projectsTokens[id]?.isSelected, id == sessionID,
                "PROJECTS \(id)", file: file, line: line
            )
        }
    }

    private static func summary(
        _ id: String,
        command: String,
        status: RemoteSessionStatus
    ) -> RemoteSessionSummary {
        RemoteSessionSummary(
            id: id,
            projectID: "p",
            title: id,
            command: command,
            createdAtUnixMs: 1,
            status: status,
            activity: .idle
        )
    }
}
