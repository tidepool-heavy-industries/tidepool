//! Finite standard boxed-tuple display, in the module that owns the class.

use crate::gen::{header, GeneratedFile};

/// Pinned GHC's boxed tuple syntax bound. The compiler suite checks this
/// projection against GHC.Settings.Constants.mAX_TUPLE_SIZE.
pub const MAX_BOXED_TUPLE_ARITY: usize = 64;

const TEMPLATE: &str = include_str!("templates/Display.hs.in");
const MARKER: &str = "-- @BOXED_TUPLE_DISPLAY_INSTANCES@";

fn tuple(names: &[String]) -> String {
    format!("({})", names.join(", "))
}

fn instances() -> String {
    let mut out = format!("-- Maximum boxed tuple display arity: {MAX_BOXED_TUPLE_ARITY}\n");
    out.push_str("instance Display a => Display (Solo a) where\n  displayTree = displayTreePrec 0\n  displayTreePrec precedence (MkSolo value) = application precedence \"MkSolo\" [displayTreePrec 11 value]\n  displayWithout keys budget (MkSolo value) = renderParts budget \"MkSolo \" \"\" [\\n -> displayWithout keys n value]\n  displayWith budget (MkSolo value) = renderParts budget \"MkSolo \" \"\" [\\n -> displayWith n value]\n\n");
    for arity in 2..=MAX_BOXED_TUPLE_ARITY {
        let names: Vec<_> = (1..=arity).map(|index| format!("a{index}")).collect();
        let constraints: Vec<_> = names.iter().map(|name| format!("Display {name}")).collect();
        let value = tuple(&names);
        let trees: Vec<_> = names
            .iter()
            .map(|name| format!("displayTree {name}"))
            .collect();
        let without: Vec<_> = names
            .iter()
            .map(|name| format!("\\n -> displayWithout keys n {name}"))
            .collect();
        let with: Vec<_> = names
            .iter()
            .map(|name| format!("\\n -> displayWith n {name}"))
            .collect();
        out.push_str(&format!(
            "instance ({}) => Display {value} where\n  displayTree {value} = treeParts \"(\" \")\" [{}]\n  displayWithout keys budget {value} = renderParts budget \"(\" \")\" [{}]\n  displayWith budget {value} = renderParts budget \"(\" \")\" [{}]\n\n",
            constraints.join(", "), trees.join(", "), without.join(", "), with.join(", ")
        ));
    }
    out
}

fn fixture_source() -> String {
    let mut out = header("-- ", "Boxed tuple display fixtures");
    out.push_str("module TupleDisplayFixtures (tupleDisplayCases) where\n\nimport Data.Text (Text)\nimport Tidepool.Inspection.Display (Display(displayTree, displayWith, displayWithout))\nimport Tidepool.Inspection.Tree (DisplayTree)\n\ntupleDisplayCases :: [(Int, (DisplayTree, (Text, Bool), (Text, Bool), DisplayTree, (Text, Bool), (Text, Bool)))]\ntupleDisplayCases =\n  [ ");
    for arity in 2..=MAX_BOXED_TUPLE_ARITY {
        if arity != 2 {
            out.push_str("\n  , ");
        }
        let values: Vec<_> = (1..=arity).map(|index| index.to_string()).collect();
        let types = vec!["Int".to_owned(); arity];
        let hidden = vec!["undefined"; arity];
        // Build literal syntax independently of the instance pattern renderer,
        // so a field-order defect cannot cancel in the executable oracle input.
        out.push_str(&format!(
            "({arity}, let value = ({}) :: ({}); hidden = ({}) :: ({}) in (displayTree value, displayWith 8192 value, displayWithout [] 8192 value, displayTree hidden, displayWith 1 hidden, displayWithout [] 1 hidden))",
            values.join(", "),
            types.join(", "),
            hidden.join(", "),
            types.join(", ")
        ));
    }
    out.push_str("\n  ]\n");
    out
}

#[must_use]
pub fn generated_files() -> Vec<GeneratedFile> {
    assert_eq!(
        TEMPLATE.matches(MARKER).count(),
        1,
        "tuple display template must have one insertion site"
    );
    vec![
        GeneratedFile {
            path: "bridge/haskell/lib/Tidepool/Inspection/Display.hs".into(),
            contents: header("-- ", "Structural value display")
                + &TEMPLATE.replace(MARKER, instances().trim_end()),
        },
        GeneratedFile {
            path: "bridge/haskell/test-display-tree/TupleDisplayFixtures.hs".into(),
            contents: fixture_source(),
        },
    ]
}
