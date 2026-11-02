{-# LANGUAGE FlexibleContexts #-}
{-# LANGUAGE OverloadedStrings #-}
module Persona.Workbench (compactErrors, publish, reloadSummary, reloadDetails) where
import Data.Text (Text)
import qualified Data.Text as T
import Tidepool.Agent.Contract
import qualified Tidepool.Reload as Reload
import Tidepool.Effects.Core (SourceRevision(..), ReloadSurfaceDiff(..), Reload, Console)
import Control.Monad.Freer (Eff, Member)
import Tidepool.Inspection (display)

-- One ordinary authoring gesture: retain the whole receipt, show only the view.
-- No automatic retry, changed consent, or hidden second reload.
publish :: (Member Reload effects, Member Console effects)
  => [Text] -> Eff effects (Either ReloadError ReloadOutcome)
publish modules = do
  receipt <- reloadSource modules
  _ <- display (reloadSummary receipt)
  pure receipt

-- Disabled: Pruned on declaration results mutates the staged notebook environment.
-- Compile rejection did not pass through this hook in the live probes.
compactErrors :: ToolCall -> ToolResult -> Annotation
compactErrors _ _ = NoAnnotation

-- Presentation only: neither publication nor its typed receipt is altered.
-- Notebook use: receipt <- reloadSource [...]; display (reloadSummary receipt).
-- Keep receipt to inspect reloadDetails or the original full typed value later.
reloadSummary :: Either ReloadError ReloadOutcome -> Text
reloadSummary receipt = case receipt of
  Left err -> "RELOAD ERROR\n" <> bounded 1200 (T.pack (show err))
  Right outcome -> case outcome of
    ReloadRetirement _ -> Reload.reloadPresenter receipt
    ReloadUnchanged active -> "UNCHANGED — " <> rev active
    ReloadPublished old new checked surface ->
      "PUBLISHED — " <> rev old <> " -> " <> rev new <> checks checked <> diff surface
    ReloadPublishedWithWarnings old new checked warnings surface ->
      "PUBLISHED WITH WARNINGS — committed; do not blindly retry\n"
      <> rev old <> " -> " <> rev new <> checks checked <> diff surface
      <> "\n" <> bounded 1200 (T.intercalate "\n" warnings)
    ReloadRejected active _ detail -> "REJECTED — active source retained: " <> rev active
      <> "\n" <> bounded 1200 detail
    ReloadRefused active _ refusal -> "REFUSED — active source retained: " <> rev active
      <> "\n" <> bounded 1200 (T.pack (show refusal))
    ReloadCancelled active -> "CANCELLED — active source: " <> rev active
    ReloadPublicationUnconfirmed revision detail ->
      "PUBLICATION UNCONFIRMED — reconcile before retrying\nReported revision: " <> rev revision
      <> "\n" <> bounded 1200 detail
  where
    rev revision = T.take 12 (revisionIdentity revision)
      <> " (generation " <> T.pack (show (revisionGeneration revision)) <> ")"
    checks [] = ""
    checks names = "\nChecked: " <> bounded 400 (T.intercalate ", " names)
    diff (ReloadSurfaceDiff added removed changed)
      | null added && null removed && null changed = "\nTool surface unchanged."
      | otherwise = "\nTool surface: " <> bounded 500
          ("added=" <> T.pack (show added) <> "; removed=" <> T.pack (show removed)
            <> "; changed=" <> T.pack (show changed))

-- Full diagnostics without dragging in the complete source-module inventory.
reloadDetails :: Either ReloadError ReloadOutcome -> Text
reloadDetails (Left err) = T.pack (show err)
reloadDetails (Right outcome) = case outcome of
  ReloadRetirement retirement -> T.pack (show retirement)
  ReloadRejected _ _ detail -> detail
  ReloadRefused _ _ refusal -> T.pack (show refusal)
  ReloadPublishedWithWarnings _ _ _ warnings _ -> T.intercalate "\n" warnings
  ReloadPublicationUnconfirmed _ detail -> detail
  _ -> "No failure or warning diagnostics."

bounded :: Int -> Text -> Text
bounded n text
  | T.length text <= n = text
  | otherwise = T.take n text <> "\n[summary truncated; full diagnostics remain in the typed receipt]"
