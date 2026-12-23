module NullaryWorkers where

import Prelude

-- Separate public bindings let component lowering keep references to the
-- aliases even when whole-module preparation substitutes their workers.
nullaryList :: [Int]
nullaryList = []
{-# NOINLINE nullaryList #-}

nullaryListAgain :: [Int]
nullaryListAgain = []
{-# NOINLINE nullaryListAgain #-}

nullaryBool :: Bool
nullaryBool = True
{-# NOINLINE nullaryBool #-}

nullaryMaybe :: Maybe Int
nullaryMaybe = Nothing
{-# NOINLINE nullaryMaybe #-}

-- Keep a first-class, undersaturated cons worker so it remains an imported
-- executable value rather than being lowered as a constructor application.
nonNullaryWorker :: Int -> [Int] -> [Int]
nonNullaryWorker = (:)
{-# NOINLINE nonNullaryWorker #-}

result :: ([Int], [Int], Bool, Maybe Int, Int -> [Int] -> [Int])
result =
  (nullaryList, nullaryListAgain, nullaryBool, nullaryMaybe
  , nonNullaryWorker)
{-# NOINLINE result #-}

-- Exercise the actual workers independently of cross-binding substitution.
-- Both list fields must reference a single interned nullary object.
workerTuple :: ([Int], [Int], Bool, Maybe Int, Int -> [Int] -> [Int])
workerTuple = ([], [], True, Nothing, nonNullaryWorker)
{-# NOINLINE workerTuple #-}

-- The defining worker is available as a real local top as well as an argument.
data Local = Local

{-# NOINLINE localArgument #-}
localArgument :: (Local -> Int) -> Int
localArgument f = f Local
