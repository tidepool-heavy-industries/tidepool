{-# LANGUAGE OverloadedStrings #-}

-- | A lazy rendering and its unconsumed suffix. Traversal never asks for the
-- length of a container or evaluates a field beyond the current allowance.
module Tidepool.Inspection.Tree
  ( DisplayTree (..)
  , renderTree
  , renderTreeWithNotice
  , DisplayState
  , ExpansionKey
  , expansionKeyNumber
  , expansionKeyFromNumber
  , displayStateText
  , displayStateKeys
  , displayStateUnavailable
  , newDisplayState
  , newDisplayStateWithNotice
  , expandDisplayState
  , expandDisplayStateWithNotice
  , treeParts
  , literalText
  , literalString
  , rawString
  , rawText
  , precedenceParens
  ) where

import Data.Text (Text)
import qualified Data.Text as T
import Numeric (showHex)
import Prelude

-- | Legacy renderers receive the remaining allowance. Their omitted detail
-- cannot be recovered without a new rendering contract; it is not a cursor.
data DisplayTree
  = TextLeaf Text
  | StringLeaf String
  | Concat [DisplayTree]
  | Group [DisplayTree]
  | LineBreak
  | LegacyLeaf (Int -> (Text, Bool))
  | Constructor Text [(Text, DisplayTree)]
  | Sequence Text Text [DisplayTree]

-- | Quote text with minimal escaping: only quotes, backslashes, and control
-- characters are escaped. Printable non-ASCII (e.g. \955) passes through
-- unescaped, unlike GHC's 'show', which numerically escapes it.
literalText :: Text -> DisplayTree
literalText = literalString . T.unpack

-- | Lazy quoted String rendering. Constructing a prefix never packs or walks
-- the whole input, including an infinite String or an unevaluated suffix.
literalString :: String -> DisplayTree
literalString value = StringLeaf ('"' : concatMap escapeChar value ++ "\"")
  where
    escapeChar '"' = "\\\""
    escapeChar '\\' = "\\\\"
    escapeChar '\n' = "\\n"
    escapeChar '\t' = "\\t"
    escapeChar '\r' = "\\r"
    escapeChar c
      | c < ' ' || c == '\DEL' = "\\x" <> showHex (fromEnum c) ";"
      | otherwise = [c]

rawString :: Int -> String -> (Text, Bool)
rawString budget value =
  let (rendered, remaining, unavailable) = renderTree budget (StringLeaf value)
  in (rendered, maybe False (const True) remaining || unavailable)

-- | A standalone text result is presented raw, bounded by the single tree
-- renderer rather than a separate truncation algorithm.
rawText :: Int -> Text -> (Text, Bool)
rawText budget value =
  let (rendered, remaining, unavailable) = renderTree budget (TextLeaf value)
  in (rendered, maybe False (const True) remaining || unavailable)

-- The cursor distinguishes a known end from a lazy child spine. Budget
-- exhaustion can retain unknown children without probing whether they are empty.
data TreeCursor
  = TreeEnd
  | TreeNode DisplayTree TreeCursor
  | TreeChildren [DisplayTree] TreeCursor

cursorTree :: TreeCursor -> DisplayTree
cursorTree = Concat . cursorNodes
  where
    cursorNodes TreeEnd = []
    cursorNodes (TreeNode node rest) = node : cursorNodes rest
    cursorNodes (TreeChildren children rest) = children ++ cursorNodes rest

-- | Render at most the requested characters, retaining the actual remaining
-- tree. The last flag reports detail omitted by a legacy custom renderer.
renderTree :: Int -> DisplayTree -> (Text, Maybe DisplayTree, Bool)
renderTree allowance tree = go (max 0 allowance) [] False (TreeNode tree TreeEnd)
  where
    go _ pieces unavailable TreeEnd = (T.concat (reverse pieces), Nothing, unavailable)
    go left pieces unavailable pending | left <= 0 =
      (T.concat (reverse pieces), Just (cursorTree pending), unavailable)
    go left pieces unavailable (TreeChildren children rest) = case children of
      [] -> go left pieces unavailable rest
      node : following -> go left pieces unavailable (TreeNode node (TreeChildren following rest))
    go left pieces unavailable (TreeNode node rest) = case node of
      Constructor name fields -> go left pieces unavailable (TreeNode (constructorTree name fields) rest)
      Sequence opening closing children -> go left pieces unavailable (TreeNode (treeParts opening closing children) rest)
      Concat children -> go left pieces unavailable (TreeChildren children rest)
      Group children ->
        let layout = if flatLength (min left (maxLineWidth + 1)) children <= maxLineWidth
              then flatten children
              else children
        in go left pieces unavailable (TreeChildren layout rest)
      LineBreak -> go (left - 1) ("\n" : pieces) unavailable rest
      TextLeaf value ->
        let (prefix, suffix) = T.splitAt left value
            remaining = if T.null suffix then rest else TreeNode (TextLeaf suffix) rest
        in go (left - T.length prefix) (prefix : pieces) unavailable remaining
      StringLeaf value ->
        let (prefix, suffix) = splitAt left value
            used = length prefix
            remaining = if used < left then rest else TreeNode (StringLeaf suffix) rest
        in go (left - used) (T.pack prefix : pieces) unavailable remaining
      LegacyLeaf render ->
        let (value, omitted) = render left
            (prefix, excess) = T.splitAt left value
        in go (left - T.length prefix) (prefix : pieces)
             (unavailable || omitted || not (T.null excess)) rest

maxLineWidth :: Int
maxLineWidth = 80

flatLength :: Int -> [DisplayTree] -> Int
flatLength limit = go 0
  where
    go count _ | count >= limit = count
    go count [] = count
    go count (tree : rest) = case tree of
      TextLeaf value -> go (count + min (limit - count) (T.length (T.take (limit - count) value))) rest
      StringLeaf value -> go (count + length (take (limit - count) value)) rest
      Constructor name fields -> go count (constructorTree name fields : rest)
      Sequence opening closing children -> go count (treeParts opening closing children : rest)
      Concat children -> go count (children ++ rest)
      Group children -> go count (children ++ rest)
      LineBreak -> go (count + 1) rest
      LegacyLeaf _ -> limit

flatten :: [DisplayTree] -> [DisplayTree]
flatten = concatMap $ \tree -> case tree of
  LineBreak -> [TextLeaf " "]
  Group children -> flatten children
  Concat children -> [Concat (flatten children)]
  other -> [other]

-- | GHC's 'showParen' for a constructor application rendered at a
-- 'showsPrec' precedence: parenthesized only above application precedence.
precedenceParens :: Int -> DisplayTree -> DisplayTree
precedenceParens precedence tree
  | precedence > 10 = Concat [TextLeaf "(", tree, TextLeaf ")"]
  | otherwise = tree

treeParts :: Text -> Text -> [DisplayTree] -> DisplayTree
treeParts opening closing children = Group
  [ TextLeaf opening
  , Concat (separate children)
  , TextLeaf closing
  ]
  where
    separate [] = []
    separate (value : rest) = value : following rest
    following [] = []
    following (value : rest) = TextLeaf "," : LineBreak : value : following rest

-- | A semantic constructor retains field boundaries for independent expansion.
constructorTree :: Text -> [(Text, DisplayTree)] -> DisplayTree
constructorTree name [] = TextLeaf name
constructorTree name fields = treeParts (name <> " {") "}"
  [Concat [TextLeaf (label <> " = "), value] | (label, value) <- fields]

-- | Keys are issued only by the traversal and remain local to one display.
newtype ExpansionKey = ExpansionKey Int deriving (Eq, Ord, Show)

expansionKeyNumber :: ExpansionKey -> Int
expansionKeyNumber (ExpansionKey key) = key

expansionKeyFromNumber :: Int -> ExpansionKey
expansionKeyFromNumber = ExpansionKey

-- | The visible page and independently retained omitted subtrees. Keeping an
-- old state is harmless: it has no shared read position or authored effects.
data DisplayState = DisplayState
  { stateText :: Text
  , stateBranches :: [(ExpansionKey, Text, DisplayTree)]
  , stateNextKey :: Int
  , stateUnavailable :: Bool
  }

displayStateText :: DisplayState -> Text
displayStateText = stateText

displayStateKeys :: DisplayState -> [(ExpansionKey, Text)]
displayStateKeys state = [(key, label) | (key, label, _) <- stateBranches state]

displayStateUnavailable :: DisplayState -> Bool
displayStateUnavailable = stateUnavailable

newDisplayState :: Int -> DisplayTree -> DisplayState
newDisplayState budget tree =
  let page = preview (max 0 budget) 0 1 "value" tree
  -- The outer constructor is available before the tree or allowance is demanded.
  in DisplayState
    { stateText = stateText page
    , stateBranches = stateBranches page
    , stateNextKey = stateNextKey page
    , stateUnavailable = stateUnavailable page
    }

-- | Expand exactly one retained subtree, preserving the keys of its siblings.
-- Invalid or already-consumed keys do not force any retained value.
expandDisplayState :: Int -> ExpansionKey -> DisplayState -> Maybe DisplayState
expandDisplayState budget selected state = choose [] (stateBranches state)
  where
    choose _ [] = Nothing
    choose prefix ((key, label, tree) : rest)
      | key == selected =
          let page = preview (max 0 budget) 0 (stateNextKey state) label tree
          in Just (DisplayState
            { stateText = stateText page
            , stateBranches = reverse prefix ++ stateBranches page ++ rest
            , stateNextKey = stateNextKey page
            , stateUnavailable = stateUnavailable state || stateUnavailable page
            })
      | otherwise = choose ((key, label, tree) : prefix) rest

-- | Presentation of a page keeps its notice outside the exact retained suffix.
renderTreeWithNotice :: Int -> DisplayTree -> (Text, Maybe DisplayTree, Bool)
renderTreeWithNotice budget tree =
  let (value, remaining, unavailable) = renderTree (max 0 (budget - T.length marker)) tree
      omitted = maybe False (const True) remaining || unavailable
      marker = boundedNotice budget "[truncated; bind page, then run page.more]"
      shownMarker = if unavailable then boundedNotice (T.length marker + 1) "[truncated; some detail unavailable]" else marker
  in (value <> if omitted then shownMarker else "", remaining, unavailable)

-- | Explicit publication reserves a visible notice, while raw state remains
-- suitable for consumers that concatenate exact suffixes.
newDisplayStateWithNotice :: Int -> DisplayTree -> DisplayState
newDisplayStateWithNotice budget = noticeState budget . newDisplayState (contentBudget budget)

expandDisplayStateWithNotice :: Int -> ExpansionKey -> DisplayState -> Maybe DisplayState
expandDisplayStateWithNotice budget key = fmap (noticeState budget) . expandDisplayState (contentBudget budget) key

contentBudget :: Int -> Int
contentBudget budget = max 0 (budget - T.length (noticeText budget))

noticeText :: Int -> Text
noticeText budget = boundedNotice budget "[truncated; expand handle key for retained detail]"

-- Keep at least one character of progress when an allowance is positive.
-- Small allowances use an unmistakable compact marker instead of cutting advice.
boundedNotice :: Int -> Text -> Text
boundedNotice budget message
  | budget > T.length message = message
  | budget > 3 = "[…]"
  | budget > 1 = "…"
  | otherwise = ""

noticeState :: Int -> DisplayState -> DisplayState
noticeState budget state = state
  { stateText = stateText state <> if null (stateBranches state) && not (stateUnavailable state) then "" else if stateUnavailable state then boundedNotice (T.length (noticeText budget) + 1) "[truncated; some detail unavailable]" else noticeText budget }

-- The per-field allowance prevents a large first field from hiding a sibling.
-- The depth and item caps stop before inspecting collapsed values. Sequence
-- traversal looks at a bounded prefix, never its length or complete spine.
-- Branch labels describe the current frontier; pagination never appends its
-- history to a label and therefore does not exhaust the metadata allowance.
preview :: Int -> Int -> Int -> Text -> DisplayTree -> DisplayState
preview budget depth next label tree
  | budget <= 0 || depth >= 2 = DisplayState
      { stateText = "", stateBranches = [(ExpansionKey next, label, tree)]
      , stateNextKey = next + 1, stateUnavailable = False }
  | otherwise = case tree of
      Constructor name [] -> ordinary (TextLeaf name)
      Constructor name fields
        | T.null name && budget <= 5 -> ordinary tree
        | budget <= 5 || T.length (T.take (budget - 5) name) >= budget - 5 ->
            constructorPrefix name fields
        | otherwise -> children (name <> " {") "}" fields
      Sequence opening closing items
        | budget <= T.length (T.take budget opening) + T.length (T.take budget closing) + 2 -> ordinary tree
        | otherwise -> sequenceChildren opening closing (0 :: Int) items
      _ -> ordinary tree
  where
    constructorPrefix name fields =
        let (value, remaining, unavailable) = renderTree budget (TextLeaf name)
            (nameBranches, following) = case remaining of
              Nothing -> ([], next)
              Just suffix -> ([(ExpansionKey next, "constructor", suffix)], next + 1)
        in DisplayState
          { stateText = value
          , stateBranches = nameBranches ++ [(ExpansionKey following, "fields", Constructor "" fields)]
          , stateNextKey = following + 1, stateUnavailable = unavailable }
    ordinary valueTree =
        let (value, remaining, unavailable) = renderTree budget valueTree
        in case remaining of
          Nothing -> DisplayState
            { stateText = value, stateBranches = []
            , stateNextKey = next, stateUnavailable = unavailable }
          Just suffix -> DisplayState
            { stateText = value, stateBranches = [(ExpansionKey next, label, suffix)]
            , stateNextKey = next + 1, stateUnavailable = unavailable }
    children opening closing fields = walk opening [] next False fields
      where
        walk value keys key unavailable pending
          | room value <= 0 =
              DisplayState
                { stateText = bounded value closing
                , stateBranches = keys ++ [(ExpansionKey key, "fields", Constructor "" pending)]
                , stateNextKey = key + 1, stateUnavailable = unavailable }
          | otherwise = case pending of
              [] -> DisplayState
                { stateText = bounded value closing, stateBranches = keys
                , stateNextKey = key, stateUnavailable = unavailable }
              (field, child) : rest -> renderChild value keys key unavailable field child rest
        renderChild value keys key unavailable field child rest =
              let prefix = (if value == opening then "" else ", ") <> field <> " = "
                  allowance = max 0 (min 128 (room (value <> prefix)))
                  page = preview allowance (depth + 1) key field child
                  marker = if null (stateBranches page) then "" else "…"
                  piece = value <> prefix <> stateText page <> marker
              in if T.length (T.take (room value + 1) prefix) > room value
                then fieldPrefix value keys key unavailable prefix field child rest
                else walk piece (keys ++ stateBranches page) (stateNextKey page) (unavailable || stateUnavailable page) rest
        fieldPrefix value keys key unavailable prefix field child rest =
              let (shown, remaining, prefixUnavailable) = renderTree (room value) (TextLeaf prefix)
                  (prefixKeys, following) = case remaining of
                    Nothing -> ([], key)
                    Just suffix -> ([(ExpansionKey key, "field name", suffix)], key + 1)
                  childKey = (ExpansionKey following, field, child)
                  restKey = (ExpansionKey (following + 1), "fields", Constructor "" rest)
              in DisplayState
                { stateText = bounded (value <> shown) closing
                , stateBranches = keys ++ prefixKeys ++ [childKey, restKey]
                , stateNextKey = following + 2, stateUnavailable = unavailable || prefixUnavailable }
        room value = budget - T.length value - T.length closing - 1
        bounded value suffix = T.take budget (value <> suffix)
    sequenceChildren opening closing count items = walk opening [] next False count items
      where
        walk value keys key unavailable index pending
          | index >= 8 || budget - T.length value - T.length closing <= 2 =
              DisplayState
                { stateText = T.take budget (value <> "…" <> closing)
                , stateBranches = keys ++ [(ExpansionKey key, "remainder", Sequence opening closing pending)]
                , stateNextKey = key + 1, stateUnavailable = unavailable }
          | otherwise = case pending of
              [] -> DisplayState
                { stateText = T.take budget (value <> closing), stateBranches = keys
                , stateNextKey = key, stateUnavailable = unavailable }
              child : rest -> renderChild value keys key unavailable index child rest
        renderChild value keys key unavailable index child rest =
              let separator = if index == count then "" else ", "
                  allowance = max 0 (min 128 (budget - T.length value - T.length separator - T.length closing - 1))
                  page = preview allowance (depth + 1) key ("[" <> T.pack (show index) <> "]") child
                  marker = if null (stateBranches page) then "" else "…"
              in walk (value <> separator <> stateText page <> marker) (keys ++ stateBranches page)
                   (stateNextKey page) (unavailable || stateUnavailable page) (index + 1) rest
