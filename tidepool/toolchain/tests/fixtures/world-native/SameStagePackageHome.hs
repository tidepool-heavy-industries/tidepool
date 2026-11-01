module Module (leaf, parent) where
import qualified Data.Text as Text

{-# NOINLINE leaf #-}
leaf :: String -> Int
leaf value = Text.length (Text.pack value)

{-# NOINLINE parent #-}
parent :: String -> Int
parent value = leaf value + 1
