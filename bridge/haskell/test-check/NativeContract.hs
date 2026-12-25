{-# LANGUAGE DataKinds, GADTs, OverloadedStrings, TypeApplications #-}
module Main where

import Control.Exception (ErrorCall (..), Exception, evaluate, throwIO, try)
import Control.Monad (unless)
import Control.Monad.Freer (Eff, interpret, run, runM, sendM)
import Control.Monad.Freer.State (State, get, modify, runState)
import Data.IORef (IORef, modifyIORef', newIORef, readIORef)
import Data.Text (Text)
import qualified Data.Text as Text
import qualified Data.Text.IO as Text
import System.Directory (createDirectoryIfMissing)
import System.Exit (ExitCode (..))
import System.Process (readProcessWithExitCode)
import qualified Tidepool.Check as Check
import Tidepool.Aeson (Value (Null))
import Tidepool.Effects.Core (RecipeCheck (..), RecipeTurnResult (..))
import Tidepool.Test.Runner

require :: String -> Bool -> IO ()
require label observed = do
  unless observed (error label)
  putStrLn ("passed: " ++ label)

throws :: String -> IO a -> IO ()
throws label action = do
  result <- try @ErrorCall action
  require label (case result of Left _ -> True; Right _ -> False)

-- The recipe workbench supplies the qualified helpers before any turn.
-- Compile the entire emitted cell as a bare action, including layout, and
-- discard its result as the resident actor does.
data CellOutcome = CellAccepted | CellRejected | CellFailed deriving (Eq, Show)
instance Exception CellOutcome

runCell :: FilePath -> FilePath -> Text -> IO CellOutcome
runCell support scratch source = do
  createDirectoryIfMissing True scratch
  let moduleSource = Text.unlines
        ([ "{-# LANGUAGE DataKinds, OverloadedStrings #-}"
         , "module Main where"
         , "import Control.Exception (evaluate)"
         , "import Control.Monad (void)"
         , "import Control.Monad.Freer (Eff, run)"
         , "import qualified Tidepool.Check (assertThat, assertEventually, assertEventuallyBy)"
         , "scopedValue :: Int"
         , "scopedValue = 42"
         , "main :: IO ()"
         , "main = evaluate (run (void cell :: Eff '[] ()))"
         , "cell ="
         ] ++ map ("  " <>) (Text.lines source))
      path = scratch ++ "/Cell.hs"
      binary = scratch ++ "/cell"
  Text.writeFile path moduleSource
  (compiled, buildOut, buildErr) <- readProcessWithExitCode "ghc"
    [ "-O0", "-fforce-recomp", "-i" ++ support
    , "-ilib", "-iactors"
    , "-outputdir", scratch, "-o", binary, path
    ] ""
  writeFile (scratch ++ "/build.log") (buildOut ++ buildErr)
  case compiled of
    ExitFailure _ -> pure CellRejected
    ExitSuccess -> do
      (completed, out, err) <- readProcessWithExitCode binary [] ""
      writeFile (scratch ++ "/execution.log") (out ++ err)
      pure $ case completed of
        ExitSuccess -> CellAccepted
        ExitFailure _ -> CellFailed

host :: IORef [Text] -> (Text -> IO RecipeTurnResult) -> Eff '[RecipeCheck, IO] a -> IO a
host successes execute = runM . interpret handler
  where
    handler :: RecipeCheck a -> Eff '[IO] a
    handler request = case request of
      RecipeRoot -> pure ("fixture", 1, 1)
      RecipeTurn actor source -> do
        unless (actor == ("fixture", 1, 1)) (error "actor identity changed")
        sendM (execute source)
      RecipeAssert name observed -> sendM $
        if observed then modifyIORef' successes (++ [name])
        else throwIO (ErrorCall (Text.unpack name))
      _ -> error "unexpected recipe effect"

boundedObservations :: IO (Either ErrorCall (), Int)
boundedObservations = do
  observations <- newIORef (0 :: Int)
  result <- try @ErrorCall $ runM $ Check.assertEventually "bounded" $
    sendM (modifyIORef' observations (+ 1) >> pure False)
  count <- readIORef observations
  pure (result, count)

cellCheck :: String -> Bool -> Text -> CellOutcome -> IO [Text]
cellCheck label awaited source expected = do
  support <- requiredInput "TIDEPOOL_TEST_EFFECTS_DIR"
  successes <- newIORef []
  let executeSource emitted = runCell support ("native-contract-cells/" ++ label) emitted >>= throwIO
      action = host successes executeSource $ do
        actor <- Check.root
        if awaited then Check.awaitCell actor (Text.pack label) source else Check.assertCell actor (Text.pack label) source
  result <- try @CellOutcome action
  require label (case result of Left outcome -> outcome == expected; Right _ -> False)
  readIORef successes

typedCellCheck :: String -> Text -> CellOutcome -> IO ()
typedCellCheck label predicate expected = do
  support <- requiredInput "TIDEPOOL_TEST_EFFECTS_DIR"
  successes <- newIORef []
  let executeSource source = runCell support ("native-contract-cells/" ++ label) source >>= throwIO
  result <- try @CellOutcome $ host successes executeSource $ do
    actor <- Check.root
    Check.awaitCellBy actor (Text.pack label) predicate "pure scopedValue"
  require label (case result of Left outcome -> outcome == expected; Right _ -> False)

tests :: TestTree
tests = testGroup "native helper contract"
  [ testCase "true assertion completes" $
      require "true" (run (Check.assertThat "true" True) == ())
  , testCase "false assertion throws" $
      throws "false" (evaluate (run (Check.assertThat "false" False)))
  , testCase "discarded false blocks continuation" $
      throws "discarded" (evaluate (run (Check.assertThat "discarded" False >> pure (42 :: Int))))
  , testCase "eventual success observes exactly three times" $ do
      let observe :: Eff '[State Int] Bool
          observe = modify @Int (+ 1) >> ((>= 3) <$> get @Int)
          (_, observations) = run (runState (0 :: Int) (Check.assertEventually "eventual" observe))
      require "three observations" (observations == 3)
  , testCase "120th observation may succeed" $ do
      let observe :: Eff '[State Int] Bool
          observe = do
            modify @Int (+ 1)
            count <- get @Int
            if count > 120 then error "observation limit exceeded" else pure (count == 120)
          (_, observations) = run (runState (0 :: Int) (Check.assertEventually "last" observe))
      require "last observation" (observations == 120)
  , testCase "120 false observations fail" $ do
      (result, _) <- boundedObservations
      require "bounded failure" (case result of Left _ -> True; Right _ -> False)
  , testCase "failed await performs exactly 120 observations" $ do
      (_, count) <- boundedObservations
      require "bounded count" (count == 120)
  , testCase "typed await returns the first matching sample" $ do
      let observe :: Eff '[State Int] (Int, Text)
          observe = modify @Int (+ 1) >> ((\n -> (n, "sample")) <$> get @Int)
          (sample, observations) = run (runState (0 :: Int)
            (Check.assertEventuallyBy "sample" ((== 3) . fst) observe))
      require "returned sample" (sample == (3, "sample") && observations == 3)
  , testCase "typed await accepts the final observation" $ do
      let observe :: Eff '[State Int] Int
          observe = modify @Int (+ 1) >> get @Int
          (sample, observations) = run (runState (0 :: Int)
            (Check.assertEventuallyBy "final" (== 120) observe))
      require "returned final sample" (sample == 120 && observations == 120)
  , testCase "typed await failure retains last sample and bound" $ do
      observations <- newIORef (0 :: Int)
      result <- try @ErrorCall $ runM $ Check.assertEventuallyBy "sentinel" (const False) $
        sendM $ do
          modifyIORef' observations (+ 1)
          count <- readIORef observations
          pure (count, "last-sentinel" :: Text)
      count <- readIORef observations
      require "last sample" (case result of
        Left failure -> "(120,\"last-sentinel\")" `Text.isInfixOf` Text.pack (show failure)
        Right _ -> False)
      require "typed bound" (count == 120)
  , testCase "typed sample cell executes in actor scope" $
      typedCellCheck "typed-sample" "(== 42)" CellAccepted
  , testCase "typed sample cell rejects an observation that never matches" $
      typedCellCheck "typed-mismatch" "(== 43)" CellFailed
  , testCase "pure assertion executes in actor scope" $
      cellCheck "scoped-true" False "scopedValue == 42" CellAccepted >> pure ()
  , testCase "case-expression assertion preserves layout" $
      cellCheck "case-predicate" False "case Just scopedValue of\n  Just value -> value == 42\n  Nothing -> False" CellAccepted >> pure ()
  , testCase "false actor cell fails" $
      cellCheck "false-cell" False "scopedValue == 0" CellFailed >> pure ()
  , testCase "non-Bool actor cell is rejected" $
      cellCheck "wrong-type" False "scopedValue" CellRejected >> pure ()
  , testCase "typed await executes in actor scope" $
      cellCheck "typed-await" True "pure (scopedValue == 42)" CellAccepted >> pure ()
  , testCase "do-action await preserves layout" $
      cellCheck "do-predicate" True "do\n  let value = scopedValue\n  pure (value == 42)" CellAccepted >> pure ()
  , testCase "non-Bool action is rejected" $
      cellCheck "wrong-action" True "pure scopedValue" CellRejected >> pure ()
  , testCase "cell boundary never counts success before accepting turn status" $
      cellCheck "uncounted-boundary" False "scopedValue == 42" CellAccepted >>= require "no premature success" . null
  , testCase "terminal replies finish ordinary turns but cannot certify an observation" $ do
      successes <- newIORef []
      let reply = host successes (const (pure (RecipeReplied Null)))
      reply $ do
        actor <- Check.root
        _ <- Check.turn actor "respond ()"
        pure ()
      throws "the observation must return" $ reply $ do
        actor <- Check.root
        Check.awaitCell actor "did not return" "respond () >> pure False"
      readIORef successes >>= require "no successful assertions" . null
  , testCase "only a commitment counts a normal assertion" $ do
      successes <- newIORef []
      let attempt result = host successes (const (pure result)) $ do
            actor <- Check.root
            Check.assertCell actor "predicate" "True"
      throws "rejected" (attempt (RecipeRejected "bad source"))
      throws "incomplete" (attempt (RecipeIncomplete "cancelled"))
      throws "replied" (attempt (RecipeReplied Null))
      attempt (RecipeCommitted Null)
      readIORef successes >>= require "one commitment" . (== ["predicate"])
  , testCase "refusal requires a rejection" $ do
      successes <- newIORef []
      let attempt result = host successes (const (pure result)) $ do
            actor <- Check.root
            Check.refuseCell actor "bad type" "pure (1 :: Bool)"
      throws "cancelled" (attempt (RecipeIncomplete "cancelled"))
      throws "returned" (attempt (RecipeCommitted Null))
      throws "replied" (attempt (RecipeReplied Null))
      attempt (RecipeRejected "bad type")
      readIORef successes >>= require "one rejection" . (== ["bad type"])
  ]

main :: IO ()
main = runTests tests
