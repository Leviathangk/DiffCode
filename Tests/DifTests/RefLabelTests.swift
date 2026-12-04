import XCTest
@testable import DifKit

/// The labels on a commit in the Log and the Git Graph (#36).
final class RefLabelTests: XCTestCase {
    private func describe(_ labels: [RefLabel]) -> [String] {
        labels.map { label in
            ([label.name] + label.remotes).joined(separator: " | ") + " (\(label.kind))"
        }
    }

    func testALocalBranchAndItsCopyOnTheRemoteMakeOneLabel() {
        let labels = RefLabel.labels(["HEAD -> refs/heads/main", "refs/remotes/origin/main", "refs/remotes/origin/HEAD",
                                      "tag: refs/tags/v1.0", "refs/remotes/origin/feature/cart", "refs/heads/feature/cart",
                                      "refs/remotes/upstream/main"])
        XCTAssertEqual(describe(labels), ["main | origin | upstream (head)", "feature/cart | origin (local)", "v1.0 (tag)"])
        XCTAssertEqual(labels[0].ref, "refs/heads/main")
        XCTAssertEqual(labels[2].ref, "refs/tags/v1.0")
    }

    func testARemoteBranchWithoutItsLocalOneKeepsItsOwnLabel() {
        let labels = RefLabel.labels(["refs/remotes/origin/fix", "refs/heads/other", "HEAD"])
        XCTAssertEqual(describe(labels), ["other (local)", "HEAD (head)", "origin/fix (remote)"])
        XCTAssertEqual(labels[2].ref, "refs/remotes/origin/fix")
        // A tag of the same name is not a branch: the remote branch stays apart.
        XCTAssertEqual(describe(RefLabel.labels(["tag: refs/tags/fix", "refs/remotes/origin/fix"])), ["fix (tag)", "origin/fix (remote)"])
    }
}
