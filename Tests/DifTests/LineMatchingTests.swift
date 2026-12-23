import XCTest
@testable import DifKit

/// Which lines of the two versions belong together (#173). The same cases as in `diff.rs`.
final class LineMatchingTests: XCTestCase {
    /// Added code often repeats lines that the old version has once, as a check for an error. The old code after it was
    /// taken for changed into the new one, and shown again below as added.
    func testAddedCodeIsNotTakenForTheCodeAfterIt() async {
        func hunk(_ left: Int, _ leftCount: Int, _ right: Int, _ rightCount: Int) -> Hunk {
            Hunk(leftStart: left, leftCount: leftCount, rightStart: right, rightCount: rightCount)
        }
        let loop = """
        int show(int argc)
        {
        	if (argc == 3)
        	{
        		for (i = 1; i <= COUNT; ++i)
        		{
        			ret = part_get(i, FALSE);
        			if (ret != 0)
        				return ret;
        			if (part.type != 0)
        				print(i, part.start);
        		}
        		return 0;
        	}
        }

        """
        let checked = """
        int show(int argc)
        {
        	check = argc == 4;
        	if (check || argc == 3)
        	{
        		if (check)
        		{
        			ret = part_check();
        			if (ret != 0)
        				return ret;
        			print("checked");
        		}
        		for (i = 1; i <= COUNT; ++i)
        		{
        			ret = part_get(i, check);
        			if (ret != 0)
        				return ret;
        			if (part.type == 0)
        				continue;
        			print(i, part.start);
        		}
        		return 0;
        	}
        }

        """
        let address = """
        url := address(host)
        if ref != "" {
        	url += "?ref=" + ref
        }
        return url

        """
        let parsed = """
        url, err := address(host)
        if err != nil {
        	return nil, err
        }
        if ref != "" {
        	url.Set("ref", ref)
        }
        return url, nil

        """
        for ignoreWhitespace in [false, true] {
            func changes(_ old: String, _ new: String) async -> [Hunk]? {
                await DiffLoader.computeHunks(old: Data(old.utf8), new: Data(new.utf8), ignoreWhitespace: ignoreWhitespace)
            }
            // The added block is one change, before the loop. Without its indentation, the last line of the loop is the same.
            let end = ignoreWhitespace ? hunk(9, 1, 17, 2) : hunk(9, 2, 17, 3)
            let first = await changes(loop, checked)
            XCTAssertEqual(first, [hunk(2, 1, 2, 2), hunk(4, 0, 5, 7), hunk(6, 1, 14, 1), end], "\(ignoreWhitespace)")
            let second = await changes(address, parsed)
            XCTAssertEqual(second, [hunk(0, 1, 0, 4), hunk(2, 1, 5, 1), hunk(4, 1, 7, 1)], "\(ignoreWhitespace)")
        }
    }
}
