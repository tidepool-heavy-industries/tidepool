{-# LANGUAGE DeriveGeneric #-}
{-# LANGUAGE FlexibleContexts #-}
{-# LANGUAGE OverloadedStrings #-}
{-# LANGUAGE ScopedTypeVariables #-}

module Browse (Input (..), Page (..), readPage, previous, recallPage) where

import Control.Monad.Freer (Eff, Member)
import qualified Data.Map.Strict as Map
import Data.Text (Text)
import qualified Data.Text as T
import GHC.Generics (Generic)
import Tidepool.Aeson.FromJSON (FromJSON, Result (..), fromJSON)
import Tidepool.Aeson.Value (Value (..), eitherDecodeValue, encodeValue, ToJSON (..))
import qualified Tidepool.Agent.Context as C
import Tidepool.Agent.Contract (ContextOrderedEffects, JsonSchema, raiseContextOrdered)
import Tidepool.Agent.Watch (Watches)
import qualified Tidepool.Command as Cmd
import Tidepool.Effects.Core
  (Commands, ContextReadWrite, Reflect, ResultReference (..), inspectResult)

data Input = Input { slot :: Text, path :: Text, firstLine :: Int, lastLine :: Int }
  deriving (Eq, Show, Generic)
instance FromJSON Input
instance ToJSON Input
instance JsonSchema Input

newtype SlotName = SlotName Text
  deriving (Eq)

slotName :: Input -> SlotName
slotName = SlotName . slot

number :: Int -> Text
number = T.pack . show

location :: Input -> Text
location p = path p <> ":" <> number (firstLine p) <> "-" <> number (lastLine p)

-- The semantic result keeps the selection with the historical contents.
-- The presenter only shows the page. This is the sole issuer of this
-- receipt in the project tool record.
data Page = Page { browseSelection :: Input, browseText :: Text }
  deriving (Generic)
instance FromJSON Page
instance ToJSON Page
instance JsonSchema Page

-- Inspect the canonical workbench item, never the rendered source text.
-- A failed read is also a committed call but its semantic result is Left.
previous :: Text -> Text -> Maybe (Input, ResultReference)
previous name = previousSlot (SlotName name)

previousSlot :: SlotName -> Text -> Maybe (Input, ResultReference)
previousSlot name raw = do
  value <- either (const Nothing) Just (eitherDecodeValue raw)
  (Page p _, ref) <- receipt value
  if slotName p == name then Just (p, ref) else Nothing

recallPage :: Member Reflect effects => ResultReference -> Eff effects (Either Text Text)
recallPage ref = do
  result <- inspectResult ref
  pure $ case result of
    Left err -> Left (T.pack (show err))
    Right value -> case receipt value of
      Just (Page _ text, actual) | actual == ref -> Right ("Historical page (file may have changed)\n" <> text)
      _ -> Left "That result is not a successful source page."

receipt :: Value -> Maybe (Page, ResultReference)
receipt (Object envelope) = do
  Object native <- Map.lookup "nativeResult" envelope
  Object op <- Map.lookup "operation" native
  Object origin <- Map.lookup "origin" op
  String run <- Map.lookup "run" origin
  String actor <- Map.lookup "actor" origin
  String incarnation <- Map.lookup "incarnation" origin
  String request <- Map.lookup "request_id" op
  String key <- Map.lookup "call_id" op
  Object body <- Map.lookup "body" native
  Array [Object item] <- Map.lookup "items" body
  value <- Map.lookup "value" item
  case fromJSON value :: Result (Either Text Page) of
    Success (Right page)
      | Map.lookup "kind" native == Just (String "workbench")
      , Map.lookup "version" native == Just (toJSON (1 :: Int))
      , Map.lookup "kind" origin == Just (String "embedded")
      , Map.lookup "status" body == Just (String "committed")
      , Map.lookup "status" item == Just (String "committed") ->
          Just (page, ResultReference run actor incarnation request key)
    _ -> Nothing
receipt _ = Nothing

putAway :: Member ContextReadWrite effects
        => SlotName -> C.ContextTextTarget -> Eff effects [C.ContextChange]
putAway name target
  | C.targetSelector target == C.ToolResultText
  , let body = C.targetText target
  , Just (p, ref) <- previousSlot name body = do
      original <- C.inspectOriginalText (C.targetReference target) C.ToolResultText
      pure $ case original of
        C.OriginalTextAvailable raw | raw == body ->
          [C.replaceText target (C.trimText "superseded source page"
            (location p <> " • recall_page " <> encodeValue (toJSON ref)))]
        _ -> []
  | otherwise = pure []

readPage :: forall effects. (Member Commands effects, Member Watches effects)
         => Input -> Eff (ContextOrderedEffects effects) (Either Text Page)
readPage p
  | firstLine p < 1 || lastLine p < firstLine p || T.null (T.strip (slot p))
    || T.null (path p) || path p == "-" = pure $ Left "Supply a slot, a file path and a positive inclusive line range."
  | otherwise = do
      let script = number (firstLine p) <> "," <> number (lastLine p) <> "p;" <> number (lastLine p) <> "q"
      result <- raiseContextOrdered $ Cmd.quiet $ Cmd.run $ Cmd.argv ["sed", "-n", script, "--", path p]
      case (Cmd.stdout result, Cmd.commandCleanup (Cmd.commandResult result)) of
        (Right body, Cmd.CommandClean) | not (T.null body) -> fmap (Right . Page p) $ do
          let page = location p <> " [" <> slot p <> "]\n" <>
                T.unlines (zipWith (\i line -> number i <> " " <> line) [firstLine p ..] (T.lines body))
          context <- C.getContext
          changes <- fmap concat (mapM (putAway (slotName p)) (C.textTargets context))
          case changes of
            [] -> pure page
            _ -> do
              let patch = C.contextPatch changes
              case C.previewContext context patch of
                Left _ -> pure page
                Right _ -> do
                  stage <- C.stageContext patch
                  pure $ page <> case stage of
                    C.ContextStaged _ -> "Previous page retirement staged."
                    C.ContextStageRefused _ -> "Previous page retained."
        (Right _, Cmd.CommandClean) -> pure $ Left "No lines at that range."
        _ -> pure $ Left ("Could not read a complete page. " <> either (const "") (T.take 300) (Cmd.stderr result))
