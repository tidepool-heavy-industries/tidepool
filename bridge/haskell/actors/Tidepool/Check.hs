{-# LANGUAGE FlexibleContexts #-}
{-# LANGUAGE MonoLocalBinds #-}
{-# LANGUAGE OverloadedStrings #-}

-- | Tools for ordinary Haskell checks of resident recipes. Only @exomonad check
-- --recipes@ installs this effect; checked actors keep their normal capabilities.
module Tidepool.Check
  ( RecipeCheck, CheckActor, Activation (..)
  , root, turn, refuseCell, activation, git, writeFile, readFile
  , present, notPresented, unconfirmed, check, restart
  , assertThat, assertEventually, assertEventuallyBy, assertCell, awaitCell, awaitCellBy
  , output, literal, gitOidLiteral, checkpoint
  ) where

import Prelude hiding (readFile, writeFile)
import Control.Monad.Freer (Eff, Member, send)
import Data.Text (Text)
import qualified Data.Text as Text
import Tidepool.Aeson (Value (..))
import qualified Tidepool.Aeson.KeyMap as KeyMap
import Tidepool.Effects.Core (RecipeCheck (..), RecipeTurnResult (..))

-- The driver checks the swarm namespace as well as exact actor incarnation.
newtype CheckActor = CheckActor (Text, Int, Int) deriving (Show, Eq)

data Activation = Activation
  { checkActor :: CheckActor
  , checkLabel :: Text
  , checkContext :: Text
  , checkModel :: Maybe Text
  } deriving (Show)

root :: Member RecipeCheck effects => Eff effects CheckActor
root = CheckActor <$> send RecipeRoot

submit :: Member RecipeCheck effects => CheckActor -> Text -> Eff effects RecipeTurnResult
submit (CheckActor actor) source = send (RecipeTurn actor source)

-- The resident machine can be latched after failure. Route the original
-- receipt through the host before attempting to raise a local exception.
failedTurn :: Member RecipeCheck effects => Text -> Eff effects a
failedTurn detail = do
  check ("Resident check turn failed: " <> detail) False
  error "RecipeAssert returned after a failed assertion"

turn :: Member RecipeCheck effects => CheckActor -> Text -> Eff effects Value
turn actor source = do
  result <- submit actor source
  case result of
    RecipeCommitted value -> pure value
    RecipeReplied value -> pure value
    RecipeRejected detail -> failedTurn detail
    RecipeIncomplete detail -> failedTurn detail

-- | Confirm a resident compiler refusal without treating it as a failed recipe.
refuseCell :: Member RecipeCheck effects => CheckActor -> Text -> Text -> Eff effects ()
refuseCell actor label source = do
  result <- submit actor source
  case result of
    RecipeRejected _ -> check label True
    _ -> check (label <> ": expected a rejection, got " <> Text.pack (show result)) False

activation :: Member RecipeCheck effects => Eff effects Activation
activation = do
  (actor, (label, context, model)) <- send RecipeActivation
  pure (Activation (CheckActor actor) label context model)

git :: Member RecipeCheck effects => CheckActor -> [Text] -> Eff effects Text
git (CheckActor actor) = send . RecipeGit actor

writeFile :: Member RecipeCheck effects => CheckActor -> Text -> Text -> Eff effects ()
writeFile (CheckActor actor) path contents = send (RecipeWrite actor path contents)

readFile :: Member RecipeCheck effects => CheckActor -> Text -> Eff effects Text
readFile (CheckActor actor) = send . RecipeRead actor

-- These exercise the native presentation seam; presentation never proves incorporation.
present :: Member RecipeCheck effects => Eff effects Text
present = send RecipePresent

notPresented :: Member RecipeCheck effects => Text -> Eff effects Text
notPresented = send . RecipeNotPresented

unconfirmed :: Member RecipeCheck effects => Text -> Eff effects Text
unconfirmed = send . RecipeUnconfirmed

-- | Assert that an observed condition is true. The host reports the expected
-- value (`True`) and this observed value when the assertion fails.
check :: Member RecipeCheck effects => Text -> Bool -> Eff effects ()
check name observed = send (RecipeAssert name observed)

-- | Fail the checked cell before returning an effect action when the predicate
-- is false. Discarding the unit result cannot discard the assertion.
assertThat :: Text -> Bool -> Eff effects ()
assertThat name observed =
  if observed then pure ()
  else error (Text.unpack ("Check assertion failed: " <> name))

-- | Observe a typed predicate at most 120 times in the checked actor.
assertEventually :: Text -> Eff effects Bool -> Eff effects ()
assertEventually name observe = assertEventuallyBy name id observe >> pure ()

-- | Return the first matching typed observation, or retain the last sample
-- in the failure after at most 120 observations.
assertEventuallyBy :: Show a => Text -> (a -> Bool) -> Eff effects a -> Eff effects a
assertEventuallyBy name matches observe = go (120 :: Int)
  where
    go remaining = do
      observed <- observe
      if matches observed then pure observed
      else if remaining == 1 then
        error (Text.unpack ("Check assertion failed: " <> name
          <> "\nLast observation: " <> Text.pack (show observed)))
      else go (remaining - 1)

-- | Evaluate a pure Bool expression in the checked actor's lexical scope.
-- The host records success only after the assertion cell completes normally.
assertCell :: Member RecipeCheck effects => CheckActor -> Text -> Text -> Eff effects ()
assertCell actor name source =
  checkExpression actor name "assertThat" [source]

-- | Await a typed effectful predicate in the checked actor's lexical scope.
awaitCell :: Member RecipeCheck effects => CheckActor -> Text -> Text -> Eff effects ()
awaitCell actor name source =
  checkExpression actor name "assertEventually" [source]

-- | Await a typed sample using a pure predicate in the actor's lexical scope.
awaitCellBy :: Member RecipeCheck effects => CheckActor -> Text -> Text -> Text -> Eff effects ()
awaitCellBy actor name predicate source =
  checkExpression actor name "assertEventuallyBy" [predicate, source]

-- The recipe workbench supplies the qualified helpers. A bare action discards
-- its result, so observing a sample needs no extra bindings in the actor.
checkExpression :: Member RecipeCheck effects => CheckActor -> Text -> Text -> [Text] -> Eff effects ()
checkExpression actor name helper arguments = do
  let argument term = " (\n" <> Text.unlines (map ("  " <>) (Text.lines term)) <> "  )"
  result <- submit actor ("Tidepool.Check." <> helper <> " " <> literal name <> foldMap argument arguments <> "\n")
  -- A terminal reply can bypass the predicate's continuation.
  case result of
    RecipeCommitted _ -> check name True
    RecipeReplied _ -> check (name <> ": actor replied before the assertion returned") False
    RecipeRejected detail -> failedTurn detail
    RecipeIncomplete detail -> failedTurn detail

-- Intentionally closes this model-free swarm, then captures the edited package.
-- Earlier CheckActor values cannot address the new swarm even if IDs repeat.
restart :: Member RecipeCheck effects => Eff effects Text
restart = send RecipeRestart

output :: Value -> Text
output = Text.intercalate "\n" . outputs

outputs :: Value -> [Text]
outputs (Object fields) = case KeyMap.lookup "items" fields of
  Just (Array items) -> [text | Object item <- items, Just (String text) <- [KeyMap.lookup "output" item]]
  _ -> []
outputs _ = []

literal :: Text -> Text
literal = Text.pack . show

-- | Render trusted `git rev-parse` output as a typed expression for a fixture cell.
gitOidLiteral :: Text -> Text
gitOidLiteral value = "(GitOid " <> literal value <> ")"

checkpoint :: Member RecipeCheck effects => CheckActor -> Text -> Text -> Text -> Eff effects Text
checkpoint actor path contents message = do
  writeFile actor path contents
  _ <- git actor ["add", "--", path]
  _ <- git actor ["-c", "commit.gpgsign=false", "commit", "--quiet", "-m", message]
  git actor ["rev-parse", "HEAD"]
