module ActivationDisplayOriginal (Task, make, direct, score) where

import qualified Data.Text as Text
import Tidepool.Inspection.Display (Display (..), WorkbenchDisplay (..))

newtype Task = Task Int

-- The preview uses both helpers. Only the make route uses step beforehand.
{-# NOINLINE step #-}
step :: Int -> Int
step n = n + 3

{-# NOINLINE score #-}
score :: Int -> Int
score n = n * 2

make :: Int -> Task
make n = Task (step n)

-- Require the Task type without demanding any code from this module.
{-# INLINE direct #-}
direct :: Int -> Task
direct = Task

instance Display Task where
  displayWith budget (Task n) =
    let text = Text.pack (show (score (step n)))
    in (Text.take budget text, Text.length text > budget)

instance WorkbenchDisplay Task where
  workbenchDisplay = displayWith 65536
  workbenchActivationDisplay = displayWith
