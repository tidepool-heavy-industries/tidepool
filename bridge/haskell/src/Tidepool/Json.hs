-- | Shared JSON string escaping for the extractor's hand-rolled JSON
-- renderers (see "Tidepool.Binders" and "Tidepool.DiagJson"). No @aeson@
-- dependency: the escaping need is small and fixed.
module Tidepool.Json
  ( jsonString, jsonStringUtf8, jsonStringContentsUtf8
  ) where

import Data.Char (ord)
import qualified Data.ByteString.Builder as B
import qualified Data.Text as T
import qualified Data.Text.Encoding as TE
import Numeric (showHex)

-- | JSON string escaping for arbitrary text.
jsonString :: String -> String
jsonString s = '"' : concatMap esc s ++ "\""

  where
    esc c | needsEscape c = escape c
          | otherwise = [c]

-- Copy ordinary text in runs. Text.pack applies the same Unicode scalar
-- replacement as the text and UTF-8 wire encoders used by the compiler.
jsonStringUtf8 :: String -> B.Builder
jsonStringUtf8 value = B.char7 '"' <> jsonStringContentsUtf8 value <> B.char7 '"'

-- Escaping is independent across chunks of the same string.
jsonStringContentsUtf8 :: String -> B.Builder
jsonStringContentsUtf8 value = contents (T.pack value)
  where
    contents text =
      let (plain, rest) = T.break needsEscape text
      in TE.encodeUtf8Builder plain <> case T.uncons rest of
        Nothing -> mempty
        Just (c, suffix) -> B.string7 (escape c) <> contents suffix

needsEscape :: Char -> Bool
needsEscape c = c == '"' || c == '\\' || c < '\x20'

escape :: Char -> String
escape '"'  = "\\\""
escape '\\' = "\\\\"
escape '\n' = "\\n"
escape '\r' = "\\r"
escape '\t' = "\\t"
escape c = let hex = showHex (ord c) "" in "\\u" ++ replicate (4 - length hex) '0' ++ hex
